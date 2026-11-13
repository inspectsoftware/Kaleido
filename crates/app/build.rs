fn main() {
    // The icon the exe shows in Explorer, the taskbar and the Start menu.
    winresource::WindowsResource::new().set_icon("assets/icon.ico").compile().expect("embed the icon");
}