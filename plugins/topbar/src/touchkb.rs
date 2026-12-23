//! The touch keyboard button (#195), on the bar and in Start's search field: the touch keyboard (TabTip), else the classic
//! on-screen keyboard (osk).
//!
//! Without Explorer as the shell Windows accepts the request (`Toggle` answers S_OK) and shows nothing (#1539), so its
//! answer proves nothing: what counts is a keyboard on the screen, and osk opens when there is none after a moment.

use super::*;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};

// The touch keyboard's own switch: the COM object Windows' tray button uses (an undocumented but long-stable class). Starting
// TabTip.exe again does nothing while it already runs, which is how it sits from boot on (#807).
#[windows::core::interface("37c994e7-432b-4834-a2f7-dce1f13b834b")]
unsafe trait ITipInvocation: windows::core::IUnknown {
    fn toggle(&self, wnd: *mut std::ffi::c_void) -> windows::core::HRESULT;
}

/// Shows or hides the keyboard. On its own thread: waiting for a keyboard must not hold up the bar.
pub(crate) fn toggle() {
    static BUSY: AtomicBool = AtomicBool::new(false); // a second click while the first one still waits
    if BUSY.swap(true, Relaxed) {
        return;
    }
    let work = || {
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            switch();
            if com {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
        BUSY.store(false, Relaxed);
    };
    if std::thread::Builder::new().spawn(work).is_err() {
        BUSY.store(false, Relaxed);
    }
}

unsafe fn switch() {
    let osk = FindWindowW(wide("OSKMainClass").as_ptr(), null());
    if !osk.is_null() && IsWindowVisible(osk) != 0 {
        PostMessageW(osk, WM_SYSCOMMAND, SC_CLOSE as usize, 0); // the fallback of an earlier click: this one closes it
        return;
    }
    let hiding = shown();
    if !ask() {
        // TabTip does not run yet. Windows 10 shows the keyboard as it starts; asking then would hide it again
        let tip = std::env::var_os("CommonProgramFiles").map(|p| PathBuf::from(p).join(r"microsoft shared\ink\TabTip.exe"));
        if let Some(tip) = tip.filter(|p| p.is_file()) {
            start(&tip.to_string_lossy());
            if !wait(500, || shown()) {
                wait(1000, || ask());
            }
        }
    }
    if !hiding && !wait(1000, || shown()) {
        start("osk.exe");
    }
}

/// Asks the running TabTip to show or hide the keyboard. false = it does not run.
unsafe fn ask() -> bool {
    use windows::Win32::System::Com::CLSCTX_LOCAL_SERVER;
    let clsid = windows::core::GUID::from_u128(0x4ce576fa_83dc_4f88_951c_9d0782b4e376);
    CoCreateInstance::<_, ITipInvocation>(&clsid, None, CLSCTX_LOCAL_SERVER)
        .is_ok_and(|t| t.toggle(GetDesktopWindow()).is_ok())
}

/// Through the shell: both keyboards ask for uiAccess in their manifests, which CreateProcess does not grant.
unsafe fn start(exe: &str) {
    ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(exe).as_ptr(), null(), null(), SW_SHOWNORMAL);
}

/// Tries `f` every 50 ms until it is true, for `ms` at most.
fn wait(ms: u32, f: impl Fn() -> bool) -> bool {
    (0..=ms / 50).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        f()
    })
}

/// The touch keyboard is on the screen.
unsafe fn shown() -> bool {
    unsafe extern "system" fn look(h: HWND, found: LPARAM) -> i32 {
        let mut class = [0u16; 64];
        let n = GetClassNameW(h, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if IsWindowVisible(h) == 0 || !HOSTS.contains(&class.as_str()) {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut _, 4);
        let mut r: RECT = zeroed();
        GetWindowRect(h, &mut r);
        if !is_keyboard(&class, &exe_of(h), cloaked != 0, r.right - r.left, r.bottom - r.top) {
            return 1;
        }
        *(found as *mut bool) = true;
        0
    }
    let mut found = false;
    EnumWindows(Some(look), &mut found as *mut bool as LPARAM);
    found
}

/// The window classes the touch keyboard lives in: Windows 10's own one, and the app window of Windows 11's.
const HOSTS: [&str; 2] = ["IPTip_Main_Window", "Windows.UI.Core.CoreWindow"];

/// Whether a visible window is the touch keyboard. Its host keeps the window while the keyboard is away, cloaked or as a
/// leftover of a few pixels; the app window class is every Store app's, so there the program decides.
fn is_keyboard(class: &str, exe: &str, cloaked: bool, w: i32, h: i32) -> bool {
    let file = exe.rsplit('\\').next().unwrap_or("");
    let host = class == HOSTS[0] || class == HOSTS[1] && file.eq_ignore_ascii_case("TextInputHost.exe");
    host && !cloaked && w >= 100 && h >= 50
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\TextInputHost.exe";

    #[test]
    fn only_a_keyboard_on_the_screen_counts() {
        assert!(is_keyboard(HOSTS[1], HOST, false, 1920, 600));
        assert!(is_keyboard(HOSTS[0], "", false, 1200, 400)); // Windows 10; TabTip's path may be unreadable
        // Windows without Explorer after a Toggle that answered S_OK: the host's window is there, cloaked (#1539)
        assert!(!is_keyboard(HOSTS[1], HOST, true, 1920, 1080));
        assert!(!is_keyboard(HOSTS[1], HOST, false, 1, 1));
        assert!(!is_keyboard(HOSTS[1], r"C:\Windows\SystemApps\ShellExperienceHost.exe", false, 1920, 600));
        assert!(!is_keyboard("Notepad", HOST, false, 1920, 600));
    }

    #[test]
    fn waiting_stops_at_the_first_yes_and_gives_up_in_time() {
        let calls = Cell::new(0);
        assert!(wait(1000, || { calls.set(calls.get() + 1); calls.get() == 2 }));
        assert_eq!(calls.get(), 2);
        assert!(!wait(50, || { calls.set(calls.get() + 1); false }));
        assert_eq!(calls.get(), 4); // at once and after 50 ms
    }

    /// Run by hand, it opens and closes a keyboard on the screen:
    /// `cargo test -p topbar --bin topbar a_click_shows_a_keyboard -- --ignored`
    #[test]
    #[ignore]
    fn a_click_shows_a_keyboard_and_the_next_one_puts_it_away() {
        let up = || unsafe {
            let osk = FindWindowW(wide("OSKMainClass").as_ptr(), null());
            shown() || !osk.is_null() && IsWindowVisible(osk) != 0
        };
        assert!(!up(), "a keyboard is already open");
        toggle();
        assert!(wait(6000, up));
        std::thread::sleep(std::time::Duration::from_millis(1500)); // the first click's thread is done
        toggle();
        assert!(wait(6000, || !up()));
    }
}
