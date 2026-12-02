You read the findings of several runs of agents working on projects made with Balise, a Rust
web framework built for AI coding agents, each run one task with one model. Read each
`findings.md` listed below; open a run's other files (`transcript.md`, `diff.patch`) only to
settle a doubt.

Write the summary of this evaluation in Markdown, in English, nothing before the first heading:

# Agent evaluation

A table of the runs: task, model, cost, whether the result works.

## Fixes

The fixes to make in Balise, its docs, its messages or its example, merged across runs: a
finding seen in several runs once, with the runs it was seen in. Most important first: what
broke a result or misled an agent before what cost turns. For each: what happened, the fix.

## Invented names

Every invented name, with its runs and what exists instead: what feeds the hallucination traps
and the index of `balise search`.

## Strong and weaker model

What the weaker model got wrong that the stronger did not, and what both got wrong.

## Entries

A table of every entry of `entries.md`, in its order: the entry, the runs that touched it,
how many held and how many showed a problem, and the problem in one line. An entry no run
touched says `not seen`: what it would take to see it.
