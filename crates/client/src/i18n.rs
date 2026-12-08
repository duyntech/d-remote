use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    Vi,
    En,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::Vi => "VI",
            Language::En => "EN",
        }
    }
}

pub struct Strings {
    pub server: &'static str,
    pub server_hint: &'static str,
    pub apply: &'static str,
    pub status_online: &'static str,
    pub status_connecting: &'static str,
    pub status_offline: &'static str,
    pub ready: &'static str,
    pub footer_file_sync: &'static str,

    // Host card
    pub allow_remote_title: &'static str,
    pub allow_remote_sub: &'static str,
    pub your_id: &'static str,
    pub session_password: &'static str,
    pub copy: &'static str,
    pub copied: &'static str,
    pub refresh: &'static str,

    // Viewer card
    pub control_remote_title: &'static str,
    pub control_remote_sub: &'static str,
    pub partner_id: &'static str,
    pub partner_id_hint: &'static str,
    pub password: &'static str,
    pub password_hint: &'static str,
    pub connect_btn: &'static str,
    pub connecting_partner: &'static str,

    // Remote viewer toolbar
    pub scale_fit: &'static str,
    pub scale_original: &'static str,
    pub fullscreen: &'static str,
    pub exit_fullscreen: &'static str,
    pub quality_fast: &'static str,
    pub quality_balanced: &'static str,
    pub quality_sharp: &'static str,
    pub disconnect: &'static str,
    pub waiting_screen: &'static str,

    // Phase 2
    pub unattended_pw: &'static str,
    pub unattended_pw_hint: &'static str,
    pub save: &'static str,
    pub saved: &'static str,
    pub address_book: &'static str,
    pub address_book_empty: &'static str,
    pub audio_on: &'static str,
    pub audio_off: &'static str,
    pub lock_host: &'static str,
    pub unlock_host: &'static str,
    pub drop_overlay: &'static str,
}

pub const VI: Strings = Strings {
    server: "Máy chủ",
    server_hint: "IP / tên miền VPS",
    apply: "Áp dụng",
    status_online: "Trực tuyến",
    status_connecting: "Đang kết nối...",
    status_offline: "Ngoại tuyến",
    ready: "Sẵn sàng",
    footer_file_sync: "Sẵn sàng chép file Ctrl+C / Ctrl+V",

    allow_remote_title: "Cho phép điều khiển",
    allow_remote_sub: "Gửi ID & mật khẩu này cho đối tác kết nối",
    your_id: "ID của bạn",
    session_password: "Mật khẩu phiên",
    copy: "Sao chép",
    copied: "Đã chép!",
    refresh: "Đổi mã",

    control_remote_title: "Điều khiển máy tính khác",
    control_remote_sub: "Nhập thông tin máy đối tác để bắt đầu phiên",
    partner_id: "ID đối tác",
    partner_id_hint: "VD: 123 456 789",
    password: "Mật khẩu",
    password_hint: "Mật khẩu 6 ký tự",
    connect_btn: "Kết nối điều khiển",
    connecting_partner: "Đang kết nối tới đối tác...",

    scale_fit: "Vừa khung",
    scale_original: "Gốc 1:1",
    fullscreen: "Toàn màn hình",
    exit_fullscreen: "Thoát toàn màn hình",
    quality_fast: "Nhanh",
    quality_balanced: "Cân bằng",
    quality_sharp: "Sắc nét",
    disconnect: "Ngắt kết nối",
    waiting_screen: "Đang chờ hình ảnh màn hình từ xa...",

    unattended_pw: "Mật khẩu cố định (Unattended)",
    unattended_pw_hint: "Để trống nếu tắt",
    save: "Lưu",
    saved: "Đã lưu!",
    address_book: "Danh bạ & Kết nối gần đây",
    address_book_empty: "Chưa có thiết bị nào — máy đã kết nối sẽ tự động lưu tại đây",
    audio_on: "Âm thanh: Bật",
    audio_off: "Âm thanh: Tắt",
    lock_host: "Khóa Host",
    unlock_host: "Mở khóa Host",
    drop_overlay: "Thả file / thư mục vào đây để gửi thẳng ra Desktop máy từ xa",
};

pub const EN: Strings = Strings {
    server: "Server",
    server_hint: "VPS IP / host",
    apply: "Apply",
    status_online: "Online",
    status_connecting: "Connecting...",
    status_offline: "Offline",
    ready: "Ready",
    footer_file_sync: "Direct Ctrl+C / Ctrl+V File Sync Ready",

    allow_remote_title: "Allow Remote Control",
    allow_remote_sub: "Share this ID & password with your partner",
    your_id: "Your ID",
    session_password: "Session Password",
    copy: "Copy",
    copied: "Copied!",
    refresh: "Refresh",

    control_remote_title: "Control Remote Computer",
    control_remote_sub: "Enter partner credentials to start session",
    partner_id: "Partner ID",
    partner_id_hint: "e.g. 123 456 789",
    password: "Password",
    password_hint: "6-character password",
    connect_btn: "Connect to Partner",
    connecting_partner: "Connecting to partner...",

    scale_fit: "Fit",
    scale_original: "1:1",
    fullscreen: "Fullscreen",
    exit_fullscreen: "Exit Fullscreen",
    quality_fast: "Fast",
    quality_balanced: "Balanced",
    quality_sharp: "Sharp",
    disconnect: "Disconnect",
    waiting_screen: "Waiting for remote screen...",

    unattended_pw: "Unattended Password (Fixed)",
    unattended_pw_hint: "Leave blank to disable",
    save: "Save",
    saved: "Saved!",
    address_book: "Address Book & Recent Devices",
    address_book_empty: "No saved devices yet — connected partners appear here automatically",
    audio_on: "Audio: On",
    audio_off: "Audio: Off",
    lock_host: "Lock Host",
    unlock_host: "Unlock Host",
    drop_overlay: "Drop files or folders here to send directly to Remote Desktop",
};

pub fn strings(lang: Language) -> &'static Strings {
    match lang {
        Language::Vi => &VI,
        Language::En => &EN,
    }
}
