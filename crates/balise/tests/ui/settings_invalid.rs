use balise::prelude::*;

#[derive(Settings)]
struct NoSection {
    name: String,
}

#[derive(Settings)]
#[settings(section = "Shop")]
struct BadSection {
    name: String,
}

#[derive(Settings)]
#[settings(section = "shop")]
struct BadTypes {
    list: Vec<String>,
}

#[derive(Settings)]
#[settings(section = "shop_secret")]
struct SecretDefault {
    #[setting(default = "x")]
    token: Secret,
}

#[derive(Settings)]
#[settings(section = "shop_timeout")]
struct BadDefault {
    #[setting(default = 30)]
    timeout: Duration,
}

#[derive(Settings)]
#[settings(section = "shop_option")]
struct OptionDefault {
    #[setting(default = "x")]
    name: Option<String>,
}

fn main() {}
