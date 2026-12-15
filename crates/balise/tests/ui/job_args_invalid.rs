use balise::prelude::*;

#[derive(JobArgs)]
struct Tuple(String);

#[derive(JobArgs)]
struct Generic<T> {
    value: T,
}

#[derive(JobArgs)]
enum Choice {
    A,
}

#[derive(JobArgs)]
struct NotStorable {
    file: std::fs::File,
}

struct Orphan;

fn queue(jobs: Jobs) {
    let _ = jobs.enqueue(Orphan);
}

fn main() {}
