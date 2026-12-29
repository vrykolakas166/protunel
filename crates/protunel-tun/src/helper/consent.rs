//! The question behind Windows' own. UAC names this program and not what it is about
//! to allow, so the elevated copy shows that itself and waits for a yes.

use protunel_tun::approval::{approve, check, list_of};
use protunel_tun::proto::exit;
use protunel_tun::win::wide;
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Console::FreeConsole;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const VIETNAMESE: u16 = 0x2a;

fn text(account: &str, items: &[String], vietnamese: bool) -> (String, String) {
    let list: String = items.iter().map(|i| format!("    {}\n", i.strip_prefix('.').unwrap_or(i))).collect();
    // ".com" takes over everything below it.
    let wide = items.iter().any(|i| !i.contains('/') && !i.trim_start_matches('.').contains('.'));
    if vietnamese {
        let warning = if wide { "\nCẢNH BÁO: danh sách có cả một tên miền cấp cao nhất. Mọi trang bên dưới nó đều bị chuyển hướng.\n" } else { "" };
        ("protunel: duyệt mạng".into(), format!(
            "Cho phép dẫn các mạng này, gồm mọi tên miền con, qua kết nối của protunel cho mọi ứng dụng trên máy này?\n\n{list}{warning}\nChỉ đồng ý khi bạn nhận ra chúng.\n\nTài khoản: {account}"))
    } else {
        let warning = if wide { "\nWARNING: this holds a whole top-level domain. Every site under it would be redirected.\n" } else { "" };
        ("protunel: approve networks".into(), format!(
            "Allow these networks, with all their subdomains, to be led through protunel's connections for every program on this computer?\n\n{list}{warning}\nSay yes only if you recognise them.\n\nAccount: {account}"))
    }
}

/// Asks, and on a yes runs `first` and writes the list. The number is a `proto::exit` code.
pub fn ask(account: &str, items: &[String], first: impl FnOnce() -> Result<(), (u32, String)>) -> Result<(), (u32, String)> {
    let failed = |message| (exit::FAILED, message);
    check(items).map_err(failed)?;
    let list = list_of(account).map_err(failed)?;
    let vietnamese = unsafe { GetUserDefaultUILanguage() } & 0x3ff == VIETNAMESE;
    let (title, question) = text(account, items, vietnamese);
    let answer = unsafe {
        // Started visible, or Windows might hide the question too; only the console goes.
        FreeConsole();
        let style = MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST;
        MessageBoxW(std::ptr::null_mut(), wide(&question).as_ptr(), wide(&title).as_ptr(), style)
    };
    if answer != IDYES {
        return Err((exit::DECLINED, "declined".into()));
    }
    first()?;
    approve(&list, items).map_err(|e| (exit::FILES, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_shows_everything() {
        let items: Vec<String> = [".corp.example", "203.0.113.0/24"].map(String::from).into();
        for vietnamese in [true, false] {
            let (_, question) = text("S-1-5-21-7", &items, vietnamese);
            assert!(question.contains("    corp.example\n    203.0.113.0/24\n") && question.contains("S-1-5-21-7"));
            assert!(!question.contains("WARNING") && !question.contains("CẢNH BÁO"));
            let (_, question) = text("S-1-5-21-7", &[".com".to_string()], vietnamese);
            assert!(question.contains("WARNING") || question.contains("CẢNH BÁO"));
        }
    }
}
