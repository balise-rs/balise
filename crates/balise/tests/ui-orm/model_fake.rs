use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Coupon {
    pub id: CouponId,
    #[field(default = 0, fake = 1)]
    pub uses: i64,
    #[field(unique, fake = 1)]
    pub code: String,
    #[field(fake = 1)]
    pub created_at: DateTime,
}

fn main() {}
