//! Dark glass in sRGB. Both front ends share the same fallback for the
//! wallpaper tint, sampled across the title, ribbon tabs and notebook rail.
pub const TOP: [(i32, u32); 6] = [
    (0, 0x090a0d),
    (15, 0x090a0d),
    (35, 0x090b11),
    (50, 0x0a0e19),
    (70, 0x0c111c),
    (100, 0x0a0d17),
];
pub const SIDE: [(i32, u32); 3] = [(0, 0x090a0d), (32, 0x090a0d), (100, 0x0a0a0c)];

// File and View share one surface, including the highlighted title and submenus.
pub const MENU_HOVER: u32 = 0x1c222d;
pub const MENU_EDGE: u32 = 0x303641;
