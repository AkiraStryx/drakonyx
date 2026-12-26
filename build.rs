fn main() {
    println!("cargo:rerun-if-changed=assets/ember.ico");
    println!("cargo:rerun-if-changed=assets/ember.manifest");
    winresource::WindowsResource::new()
        .set("FileDescription", "Ember")
        .set("ProductName", "Ember")
        .set_icon_with_id("assets/ember.ico", "1")
        .set_manifest_file("assets/ember.manifest")
        .compile()
        .expect("embedding the icon");
}
