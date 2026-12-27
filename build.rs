fn main() {
    println!("cargo:rerun-if-changed=assets/drakonyx.ico");
    println!("cargo:rerun-if-changed=assets/drakonyx.manifest");
    winresource::WindowsResource::new()
        .set("FileDescription", "Drakonyx")
        .set("ProductName", "Drakonyx")
        .set_icon_with_id("assets/drakonyx.ico", "1")
        .set_manifest_file("assets/drakonyx.manifest")
        .compile()
        .expect("embedding the icon");
}
