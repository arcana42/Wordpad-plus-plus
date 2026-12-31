//! HTTPS to the Syncthing on this computer, through the system's own TLS.
//! Its certificate is one it made itself, so instead of asking an authority,
//! the certificate has to be the very one in Syncthing's folder. Until that
//! is settled nothing is sent, the access key above all.
use super::syncthing::Failure;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;

fn pem(path: &Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|_| Failure::NoHttps("its certificate can't be read".into()))
}

#[cfg(windows)]
pub fn talk(_: SocketAddr, stream: TcpStream, certificate: &Path, message: &[u8]) -> Result<Vec<u8>, Failure> {
    use schannel::cert_context::CertContext;
    use schannel::schannel_cred::{Direction, SchannelCred};
    use schannel::tls_stream::{Builder, HandshakeError};
    use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc};
    let failed = |e: std::io::Error| Failure::NoHttps(e.to_string());
    // The first certificate in the file is the server's.
    let own = CertContext::from_pem(&pem(certificate)?).map_err(failed)?.to_der().to_vec();
    let refused = Arc::new(AtomicBool::new(false));
    let told = refused.clone();
    let credential = SchannelCred::builder().acquire(Direction::Outbound).map_err(failed)?;
    let stream = Builder::new()
        .verify_callback(move |check| {
            let same = check.chain().and_then(|c| c.get(0)).is_some_and(|c| c.to_der() == own);
            told.store(!same, Relaxed);
            if same { Ok(()) } else { Err(std::io::ErrorKind::PermissionDenied.into()) }
        })
        .connect(credential, stream)
        .map_err(|e| match e {
            _ if refused.load(Relaxed) => Failure::Certificate,
            HandshakeError::Failure(e) => failed(e),
            HandshakeError::Interrupted(_) => Failure::NoHttps("no answer".into()),
        })?;
    super::syncthing::talk(stream, message).map_err(|e| Failure::Broken(e.to_string()))
}

#[cfg(not(windows))]
pub fn talk(address: SocketAddr, plain: TcpStream, certificate: &Path, message: &[u8]) -> Result<Vec<u8>, Failure> {
    use gtk::{gio, prelude::*};
    use std::io::Read;
    drop(plain);
    let failed = |e: gio::glib::Error| Failure::NoHttps(e.message().to_string());
    if !gio::TlsBackend::default().supports_tls() {
        return Err(Failure::NoHttps("the package glib-networking is missing".into()));
    }
    let own = gio::TlsCertificate::from_pem(&pem(certificate)?).map_err(failed)?;
    let client = gio::SocketClient::new();
    client.set_timeout(20);
    client.set_enable_proxy(false);
    let to = gio::InetSocketAddress::new(&gio::InetAddress::from(address.ip()), address.port());
    let connection = SocketClientExt::connect(&client, &to, gio::Cancellable::NONE).map_err(|_| Failure::Connect)?;
    let tls = gio::TlsClientConnection::new(&connection, None::<&gio::SocketConnectable>).map_err(failed)?;
    // Asks about every certificate, also one an authority vouches for.
    tls.set_database(None::<&gio::TlsDatabase>);
    let refused = std::rc::Rc::new(std::cell::Cell::new(false));
    let told = refused.clone();
    tls.connect_accept_certificate(move |_, theirs, _| {
        told.set(!theirs.is_same(&own));
        !told.get()
    });
    tls.handshake(gio::Cancellable::NONE).map_err(|e| if refused.get() { Failure::Certificate } else { failed(e) })?;
    let broken = |e: gio::glib::Error| Failure::Broken(e.message().to_string());
    match tls.output_stream().write_all(message, gio::Cancellable::NONE).map_err(broken)? {
        (_, None) => {}
        (_, Some(e)) => return Err(broken(e)),
    }
    let mut answer = Vec::new();
    Read::take(tls.input_stream().into_read(), 64 << 20)
        .read_to_end(&mut answer).map_err(|e| Failure::Broken(e.to_string()))?;
    Ok(answer)
}
