//! `SendInput`. Task 3.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE,
};

use crate::{win_hook::OUR_TAG, KeyEvent};

/// One event as `SendInput` takes it, tagged ours. An event of the typist's (`vk` 0) goes by scan code, as from a
/// keyboard. One being sent on after the hook kept it goes with the virtual key Windows gave it as well, so it arrives
/// as it would have (numpad, Pause, keys that have no scan code).
pub fn input_of(event: &KeyEvent) -> INPUT {
    let mut flags = 0;
    if event.vk == 0 {
        flags |= KEYEVENTF_SCANCODE;
    }
    if event.id.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !event.down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: event.vk,
                wScan: event.id.scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OUR_TAG,
            },
        },
    }
}

/// Send a batch in one call, tagged `win_hook::OUR_TAG`. Calls the hooks before it returns.
pub fn send(batch: &[KeyEvent]) {
    if batch.is_empty() {
        return;
    }
    let inputs: Vec<INPUT> = batch.iter().map(input_of).collect();
    // SAFETY: `inputs` holds that many INPUTs of that size. What Windows refuses (a window of higher privilege has
    // the focus) it refuses without saying so: there is nothing to do with the result.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}
