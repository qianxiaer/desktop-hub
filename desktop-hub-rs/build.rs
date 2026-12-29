fn main() {
    println!("cargo:rerun-if-changed=../app_icon.ico");
    slint_build::compile("ui/app.slint").expect("Slint build failed");

    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        let ico_path = std::path::Path::new("../app_icon.ico");
        if ico_path.exists() {
            res.set_icon(ico_path.to_str().unwrap());
        }
        res.set("ProductName", "DesktopHub");
        res.set("FileDescription", "DesktopHub - 桌面极简收纳盒");
        res.compile().expect("Windows resource compilation failed");
    }
}
