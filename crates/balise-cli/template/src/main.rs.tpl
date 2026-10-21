{{#if example}}mod orders;
{{/if}}{{#if orm}}// The datasets of the dev database: in dev and test builds only.
#[cfg(any(test, feature = "dev"))]
mod seeds;
{{/if}}
fn main() {
    balise::run!();
}
