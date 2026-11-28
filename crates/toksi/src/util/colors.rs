// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/util/colors.rs
// created: 2026-10-05
// lastModified: 2026-10-31

use std::sync::atomic::{AtomicBool, Ordering};

static VT_READY: AtomicBool = AtomicBool::new(true);

pub fn vt_ready() -> bool {
    VT_READY.load(Ordering::Relaxed)
}

pub fn set_vt_ready(ready: bool) {
    VT_READY.store(ready, Ordering::Relaxed);
}

pub fn stdout_is_tty() -> bool {
    crossterm::tty::IsTty::is_tty(&std::io::stdout())
}

pub fn stdin_is_tty() -> bool {
    crossterm::tty::IsTty::is_tty(&std::io::stdin())
}

pub fn stdout_ansi() -> bool {
    stdout_is_tty() && vt_ready()
}

pub fn running_inside_claude_code() -> bool {
    std::env::var("CLAUDECODE").unwrap_or_default() == "1"
        || std::env::var("CLAUDE_CODE_CHILD_SESSION").unwrap_or_default() == "1"
}

pub fn interactive_tty() -> bool {
    stdin_is_tty() && stdout_is_tty() && !running_inside_claude_code()
}

pub fn colors_enabled() -> bool {
    stdout_is_tty()
        && vt_ready()
        && std::env::var("NO_COLOR").map(|v| v.is_empty()).unwrap_or(true)
        && std::env::var("TERM").unwrap_or_default() != "dumb"
}

fn wrap(open: u8, close: u8, s: &str) -> String {
    if colors_enabled() {
        format!("\x1b[{}m{}\x1b[{}m", open, s, close)
    } else {
        s.to_string()
    }
}

fn wrap_fg256(n: u8, s: &str) -> String {
    if colors_enabled() {
        format!("\x1b[38;5;{}m{}\x1b[39m", n, s)
    } else {
        s.to_string()
    }
}

pub struct Colors;

impl Colors {
    pub fn bold(&self, s: &str) -> String { wrap(1, 22, s) }
    pub fn dim(&self, s: &str) -> String { wrap(2, 22, s) }
    pub fn italic(&self, s: &str) -> String { wrap(3, 23, s) }
    pub fn underline(&self, s: &str) -> String { wrap(4, 24, s) }
    pub fn inverse(&self, s: &str) -> String { wrap(7, 27, s) }
    pub fn red(&self, s: &str) -> String { wrap(31, 39, s) }
    pub fn green(&self, s: &str) -> String { wrap(32, 39, s) }
    pub fn yellow(&self, s: &str) -> String { wrap(33, 39, s) }
    pub fn blue(&self, s: &str) -> String { wrap(34, 39, s) }
    pub fn magenta(&self, s: &str) -> String { wrap(35, 39, s) }
    pub fn cyan(&self, s: &str) -> String { wrap(36, 39, s) }
    pub fn gray(&self, s: &str) -> String { wrap(90, 39, s) }
    pub fn orange(&self, s: &str) -> String { wrap_fg256(208, s) }
    pub fn soft(&self, s: &str) -> String { wrap_fg256(111, s) }
}

pub static C: Colors = Colors;

fn legacy_win_console() -> bool {
    if !cfg!(windows) {
        return false;
    }
    std::env::var("WT_SESSION").unwrap_or_default().is_empty()
        && std::env::var("TERM_PROGRAM").unwrap_or_default().is_empty()
        && std::env::var("ConEmuANSI").unwrap_or_default() != "ON"
        && std::env::var("TERM").unwrap_or_default().is_empty()
}

pub fn glyphs_enabled() -> bool {
    colors_enabled() && !legacy_win_console()
}

pub fn pick<'a>(uni: &'a str, ascii: &'a str) -> &'a str {
    if glyphs_enabled() {
        uni
    } else {
        ascii
    }
}

pub struct Symbols;

impl Symbols {
    pub fn bullet(&self) -> &str { pick("\u{2022}", "*") }
    pub fn arrow(&self) -> &str { pick("\u{203A}", ">") }
    pub fn check(&self) -> &str { pick("\u{2714}", "v") }
    pub fn cross(&self) -> &str { pick("\u{2716}", "x") }
    pub fn warn(&self) -> &str { pick("\u{26A0}", "!") }
    pub fn info(&self) -> &str { pick("\u{2139}", "i") }
    pub fn selected(&self) -> &str { pick("\u{25C9}", "(x)") }
    pub fn unselected(&self) -> &str { pick("\u{25EF}", "( )") }
    pub fn disabled(&self) -> &str { pick("\u{00B7}", " - ") }
    pub fn pointer(&self) -> &str { pick("\u{276F}", ">") }
}

pub static SYM: Symbols = Symbols;

pub struct Sym;
impl Sym {
    pub const CHECK: &'static str = "\u{2714}";
    pub const WARN: &'static str = "\u{26A0}";
    pub const INFO: &'static str = "\u{2139}";
    pub const BULLET: &'static str = "\u{2022}";
    pub const CROSS: &'static str = "\u{2716}";
    pub const ARROW: &'static str = "\u{203A}";
    pub const SELECTED: &'static str = "\u{25C9}";
    pub const UNSELECTED: &'static str = "\u{25EF}";
    pub const DISABLED: &'static str = "\u{00B7}";
    pub const POINTER: &'static str = "\u{276F}";
}

pub fn rule(width: usize) -> String {
    pick("\u{2500}", "-").repeat(width)
}
