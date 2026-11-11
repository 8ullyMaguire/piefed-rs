# follow / syndicate / notify — adoption

Measured shape: **three systems with a pivot**. `user_follows`, `user_follower` (derived), `user_follow_request`, `favorites`, `post_bookmark`,
`post_reply_bookmark` for following; `notifications` for delivery; `notification_subscription` links the two, so the data is joined but the verbs live in
separate code paths.

Merge: `user_follows` + `user_follow_request` → one `follow` with a status column (`user_follower` is a derived view of it, not a table); bookmarks and
favorites become subject types of the same object; `notification_subscription` becomes `follow_delivery`.

Two constraints specific to a port: **do not mutate a ported noun** — the new tables are additions, and the existing endpoints keep their responses; and the
feed URLs already exist (71 matches), so this is joining, not writing.

The rule (ADR 0049, estate): **follow, syndicate and notify are one object with three verbs, not three systems.**

    follow(id, actor, subject_type, subject_id, created_at, position)
    follow_delivery(follow_id, channel, target, enabled, last_delivered_at, watermark, cursor)

    channels = rss | atom | activitypub | email | webpush | digest | webhook

Rules that apply here: the follow row is the only subscription model (a new subject is a *subject type*, never a table); every follow is syndicated from an
existing `<subject>/feed.xml` that is the same query as the page; notification is a channel on the follow, not a separate setting; the watermark is an **id**
not a timestamp (imports arrive with old `posted_at`); one page shows follow + feed URL + channels; a private feed URL is an opaque revocable token held by
`follow_delivery`.

Gate (run it before claiming the member conforms):

    # no parallel notification system outside the follow object
    grep -rIl "create table .*notification" migrations/ | wc -l          # 0
    # every followable subject answers a feed, and the ids equal the page's
    curl -s <subject>/feed.xml | grep -c "<entry>"                        # > 0
    # switching a channel off keeps the follow; deleting the follow removes every channel
