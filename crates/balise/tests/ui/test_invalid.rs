#[balise::test]
fn not_async() {}

#[balise::test]
async fn unknown_parameter(port: u16) {
    let _ = port;
}

#[balise::test]
async fn http_parameter(app: TestApp, http: Http) {
    let _ = (app, http);
}

fn main() {}
