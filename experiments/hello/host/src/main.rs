use hyperlight_host::SandboxBuilder;

fn main() -> hyperlight_host::Result<()> {
    // Build a sandbox from the guest binary, registering the host function the guest calls.
    let mut sandbox = SandboxBuilder::from_file(
        "../guest/target/aarch64-hyperlight-none/debug/hello-guest",
    )
    .host_function("GetWeekday", weekday)
    .build()?;

    let result: String = sandbox.call("SayHello", "World".to_string())?;
    println!("{result}");

    let sum: i32 = sandbox.call("Add", (2_i32, 3_i32))?;
    println!("2 + 3 = {sum}");

    // Guest state persists between calls; a snapshot lets us reset it.
    let snapshot = sandbox.snapshot()?;
    for _ in 0..3 {
        let count: i32 = sandbox.call("Increment", ())?;
        println!("count = {count}");
    }
    sandbox.restore(snapshot)?;
    let count: i32 = sandbox.call("Increment", ())?;
    println!("count after restore = {count}");
    Ok(())
}

fn weekday() -> hyperlight_host::Result<String> {
    Ok("Monday".to_string())
}
