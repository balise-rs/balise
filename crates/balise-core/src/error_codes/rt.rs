//! `RT`: realtime, the channels clients subscribe to.

codes! {
    RT0001 {
        title: "A subscriber too slow",
        message: "A client did not read its events fast enough: {buffer} waited for it, and it was disconnected",
        fix: "Nothing to fix for one client on a slow network: it reconnects and reads again what it shows. If it happens often, publish less (one event per change, not per row), or raise `realtime.buffer` in `balise.toml`.",
        explanation: r#"
Each connection of a client has a bounded buffer of events, `realtime.buffer` in
`balise.toml` (256 by default): a client that does not read them fast enough would make the
server keep them all. Once its buffer is full, it is disconnected instead, with this code.
The client reconnects, and reads again what it shows: the events it missed are not sent
again.
"#,
    }
    RT0002 {
        title: "No channel at this path",
        message: "No channel answers `{path}`",
        fix: "Subscribe to a path a `#[channel]` declares: `balise routes` lists them, each marked `channel`.",
        explanation: r#"
A client subscribes to a channel by its path, as it would call a route: the path of a
`#[channel("/shops/{shop_id}/orders")]` with its parameters, `/shops/shop_1/orders`. A path
no channel declares, or a route that is not a channel, is refused with this code; the
other channels of the connection are not affected.
"#,
    }
    RT0003 {
        title: "A subscription withdrawn",
        message: "The channel `{path}` refused its subscriber when it was checked again ({code}): the subscription is closed",
        fix: "Nothing to fix when the permission was taken away on purpose. Otherwise, read the error its handler returns now: it is checked again every `realtime.recheck`.",
        explanation: r#"
A channel's handler decides who may subscribe. It runs when a client subscribes, and again
every `realtime.recheck` (60 seconds by default) for as long as the subscription lasts:
a permission taken away in between closes it, with this code, instead of letting events
through until the client leaves.
"#,
    }
    RT0004 {
        title: "The server stops",
        message: "The server is stopping: its subscriptions are closed",
        fix: "Nothing to fix: the client subscribes again once the server is back, or on another instance, and reads again what it shows.",
        explanation: r#"
On a graceful shutdown, the server closes its subscriptions with this code before it
waits for the requests in progress: a subscription never ends by itself, and would hold
the shutdown until its timeout.
"#,
    }
    RT0005 {
        title: "Too many channels on one connection",
        message: "The channel `{path}` is refused: a connection subscribes to {max} channels at most",
        fix: "Subscribe to fewer channels on one page: one channel of a list, not one per row. If a page needs more, raise `realtime.max_channels` in `balise.toml`.",
        explanation: r#"
Each channel of a connection runs its handler when subscribed, and again every
`realtime.recheck`: a client that asked for thousands would make the server run thousands
of handlers. A connection subscribes to `realtime.max_channels` channels at most (50 by
default); those past it are refused with this code, and the others work.
"#,
    }
    RT0006 {
        title: "The session of a connection ended",
        message: "The session of this connection ended: its subscriptions are closed",
        fix: "Nothing to fix when the user signed out, or their sessions were revoked: the client subscribes again, as whoever it is now, and each channel's handler decides again.",
        explanation: r#"
A subscription is allowed by its channel's handler, with the cookies of its connection.
When the session of those cookies ends (signed out, or revoked after a password reset),
its connections are closed at once with this code, rather than at the next check of
`realtime.recheck`: no event goes to a session that no longer is.
"#,
    }
    RT0007 {
        title: "A channel's source ended",
        message: "The source of the channel `{path}` ended: its subscriptions are closed",
        fix: "Nothing to fix when what it follows is over. Otherwise, loop in the source for as long as it has events to send: it is stopped for you after the last subscriber leaves.",
        explanation: r#"
A channel fed by `Channel::fed_by` runs its source while someone is subscribed. A source that
returns `Ok(())` has nothing more to send, so its subscribers are told, with this code, rather
than left waiting. Subscribing again starts a new source. A source that returns an error closes
its subscriptions with that error instead; Balise does not restart it.
"#,
    }
}
