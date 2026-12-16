use hyperlight_host::SandboxBuilder;
fn main() {
    let mut sb = SandboxBuilder::from_file("/tmp/probe-wx.elf").scratch_size(4 << 20).build().unwrap();
    let before: String = sb.call("DescribeMappings", ()).unwrap();
    let changed: i32 = sb.call("ProtectCode", ()).unwrap();
    let after: String = sb.call("DescribeMappings", ()).unwrap();
    println!("BEFORE ProtectCode:\n{before}");
    println!("ProtectCode visited {changed} mapping(s)\n");
    println!("AFTER ProtectCode:\n{after}");
}
