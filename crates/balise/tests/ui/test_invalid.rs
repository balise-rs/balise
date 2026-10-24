#[balise::test]
fn not_async() {}

#[balise::test]
async fn unknown_parameter(port: u16) {
    let _ = port;
}

fn main() {}
