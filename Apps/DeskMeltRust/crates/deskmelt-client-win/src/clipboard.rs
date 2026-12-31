//! The Windows clipboard of the client (`PasteboardBridge` and `MacClipboard` on the Mac). Nothing listens for changes:
//! like the Mac client, it sends the clipboard when a remote window comes to the front and the clipboard changed since
//! it was last sent or written on that connection (`HostConnection.sendClipboardIfChanged`), and writes what a server
//! sends. Everything runs on the UI thread, with the hidden events window as the clipboard's owner. Reading and writing
//! are `dm_win::clipboard`, shared with the server.

use std::cell::RefCell;

use dm_client_core::driver::Handle;
use dm_core::clipboard::ClipboardIsolationGuard;
use dm_protocol::{ClipboardContent, ControlMessage};
use dm_win::clipboard::{Written, read};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

thread_local! {
    /// Tracks per-connection sequence numbers AND remote clipboard origin so content received from Server A is NEVER
    /// relayed to Server B / Server C in multi-host sessions.
    static GUARD: RefCell<ClipboardIsolationGuard> = RefCell::new(ClipboardIsolationGuard::default());
}

fn owner() -> HWND {
    crate::app::events_window()
}

/// A server's clipboard becomes this computer's, tagged with its origin connection for cross-device isolation.
pub fn apply(connection: u32, content: &ClipboardContent) {
    let window = owner();
    dm_win::log!("clipboard: connection {connection} sent {} bytes", content.representations.iter().map(|r| r.data.len()).sum::<usize>());
    match dm_win::clipboard::write(window, content) {
        Written::Done => {}
        // Nothing was written: what this computer copied since is still to be sent (review R8).
        Written::Busy => {
            dm_win::log!("clipboard: busy; a server's clipboard was not taken");
            return;
        }
        Written::TiffNotConverted => dm_win::log!("clipboard: a TIFF image could not be converted"),
        // The clipboard is as it was: its sequence number is no record of what was sent (review R13).
        Written::Nothing => {
            dm_win::log!("clipboard: nothing in a server's clipboard could be written");
            return;
        }
    }
    let sequence = unsafe { GetClipboardSequenceNumber() };
    GUARD.with(|guard| guard.borrow_mut().note_remote_applied(connection, sequence));
}

/// A remote window came to the front: the server gets the clipboard ONLY if it was locally modified (never relaying
/// clipboard content originated from another connected remote server).
pub fn send_if_changed(connection: u32, handle: &Handle, shares: bool) {
    if !shares {
        return;
    }
    let sequence = unsafe { GetClipboardSequenceNumber() };
    let decision = GUARD.with(|guard| guard.borrow_mut().check_outbound(connection, sequence));
    match decision {
        dm_core::clipboard::OutboundClipboard::Send => match read(owner()) {
            Some(content) => {
                dm_win::log!("clipboard: sent {} bytes to connection {connection}", content.representations.iter().map(|r| r.data.len()).sum::<usize>());
                handle.send_control(ControlMessage::Clipboard { value: content });
            }
            None => dm_win::log!("clipboard: nothing to send to connection {connection} (empty, excluded or busy)"),
        },
        dm_core::clipboard::OutboundClipboard::SuppressedCrossDevice { origin_connection } => {
            dm_win::log!("clipboard: isolated cross-device relay from connection {origin_connection} to {connection}");
        }
        dm_core::clipboard::OutboundClipboard::Unchanged => {}
    }
}

/// Puts `text` on the clipboard (the copy buttons of the settings window).
pub fn set_text(window: HWND, text: &str) {
    if !dm_win::clipboard::set_text(window, text) {
        dm_win::log!("clipboard: busy; the text was not copied");
    }
}
