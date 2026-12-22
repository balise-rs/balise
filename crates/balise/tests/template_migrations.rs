//! The tables of the template's example resource, as everyone's, and of the modules, from which `balise new`
//! assembles the draft migration of a new project. In a test binary of its own: the models of
//! a binary are its tables.

#[allow(dead_code)]
#[path = "../../balise-cli/template/src/orders/public/model.rs"]
mod model;

mod template_parts;

#[test]
fn the_template_tables_follow_the_models() {
    template_parts::check(&[
        ("orders", &|table| table == "orders"),
        ("auth", &|table| {
            [
                "balise_sessions",
                "balise_sign_in_failures",
                "balise_devices",
                "balise_auth_tokens",
            ]
            .contains(&table)
        }),
        ("mail", &|table| table == "balise_outbox"),
        ("jobs", &|table| {
            table == "balise_jobs" || table == "balise_job_schedules" || table == "balise_job_rates"
        }),
    ]);
}
