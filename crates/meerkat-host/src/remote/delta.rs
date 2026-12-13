//! Incremental reads of a message window. Each item a client is sent carries a tag; the
//! client names what it holds by those tags, and a reply sends only the items from the
//! first one that changed. A streaming reply grows in place, so the item the client holds
//! the start of is sent as the text that follows it.
use super::protocol::pb;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use prost::Message as _;

/// Most tags a client may name: a window is at most this many items.
pub const MAX_TAGS: usize = 100;

/// What a client holds of a window: the tags of its items from absolute index `start`,
/// as it was given them, and the UTF-8 length of the last one's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Since {
    pub start: usize,
    pub tags: Vec<String>,
    pub length: usize,
}

impl Since {
    pub fn valid(&self) -> bool {
        self.tags.len() <= MAX_TAGS && self.tags.iter().all(|tag| tag.len() <= 16)
    }
}

impl From<pb::Since> for Since {
    fn from(since: pb::Since) -> Self {
        let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        Self {
            start: size(since.start),
            tags: since.tags,
            length: size(since.length),
        }
    }
}

/// `item`'s tag: the first 8 bytes of the SHA-256 of its encoding without its own tag
/// `v`. Opaque to clients, and only compared within one Host run.
pub fn tag(item: &pb::Item) -> String {
    let bytes = if item.v.is_empty() {
        item.encode_to_vec()
    } else {
        pb::Item {
            v: String::new(),
            ..item.clone()
        }
        .encode_to_vec()
    };
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    URL_SAFE_NO_PAD.encode(&digest.as_ref()[..8])
}

/// The window `items`, whose first is at absolute index `start`, as a client holding
/// `since` is sent it: from the first item it lacks, each tagged `v`. Returns that
/// item's index with the items. The first may be an [`pb::Append`] under its `index`: the
/// client's last item, grown by that text.
pub fn window(start: usize, items: Vec<pb::Item>, since: Option<&Since>) -> (usize, Vec<pb::Item>) {
    let tags: Vec<String> = items.iter().map(tag).collect();
    let held = since.map_or(0, |since| held(start, &tags, since));
    let from = start + held;
    let sent = items
        .into_iter()
        .zip(tags)
        .skip(held)
        .enumerate()
        .map(|(i, (item, tag))| {
            let mut item = match since.filter(|_| i == 0).and_then(|s| grown(&item, from, s)) {
                Some(text) => pb::Item {
                    index: item.index,
                    kind: Some(pb::item::Kind::Append(pb::Append { text })),
                    ..Default::default()
                },
                None => item,
            };
            item.v = tag;
            item
        })
        .collect();
    (from, sent)
}

/// How many of the window's items, from its start, the client holds as they are.
fn held(start: usize, tags: &[String], since: &Since) -> usize {
    let Some(skip) = start.checked_sub(since.start) else {
        // The window begins before what the client holds.
        return 0;
    };
    tags.iter()
        .zip(since.tags.iter().skip(skip))
        .take_while(|(tag, held)| tag == held)
        .count()
}

/// The text `item`, at absolute index `at`, added to the client's last item, when that
/// is `item` as it was before: the same but for a text that has grown since. A length
/// inside a character names no text `item` began with, so it is sent whole.
fn grown(item: &pb::Item, at: usize, since: &Since) -> Option<String> {
    if since.start + since.tags.len() != at + 1 {
        return None;
    }
    let Some(pb::item::Kind::Message(message)) = &item.kind else {
        return None;
    };
    let text = &message.text;
    let before = text
        .get(..since.length)
        .filter(|_| since.length < text.len())?;
    let mut earlier = item.clone();
    if let Some(pb::item::Kind::Message(message)) = &mut earlier.kind {
        message.text = before.to_owned();
    }
    (Some(&tag(&earlier)) == since.tags.last()).then(|| text[since.length..].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(index: u64, text: &str) -> pb::Item {
        pb::Item {
            index,
            kind: Some(pb::item::Kind::Message(pb::Message {
                role: pb::Role::Assistant as i32,
                text: text.into(),
                ..Default::default()
            })),
            ..Default::default()
        }
    }
    fn text(item: &pb::Item) -> &str {
        match &item.kind {
            Some(pb::item::Kind::Message(m)) => &m.text,
            Some(pb::item::Kind::Append(a)) => &a.text,
            _ => panic!("{item:?}"),
        }
    }
    fn appended(item: &pb::Item) -> Option<&str> {
        match &item.kind {
            Some(pb::item::Kind::Append(a)) => Some(&a.text),
            _ => None,
        }
    }
    fn fork(item: &mut pb::Item) {
        if let Some(pb::item::Kind::Message(m)) = &mut item.kind {
            m.fork_id = Some("turn".into());
        }
    }
    /// What a client holds after being sent `items` from `start`.
    fn holding(start: usize, items: &[pb::Item]) -> Since {
        Since {
            start,
            tags: items.iter().map(tag).collect(),
            length: items.last().map_or(0, |m| text(m).len()),
        }
    }

    #[test]
    fn tag_ignores_v() {
        let item = message(0, "a");
        let tagged = pb::Item {
            v: "anything".into(),
            ..item.clone()
        };
        assert_eq!(tag(&item), tag(&tagged));
        assert_ne!(tag(&item), tag(&message(0, "b")));
    }

    #[test]
    fn a_first_read_sends_every_item_tagged() {
        let items = vec![message(3, "a"), message(4, "b")];
        let (from, sent) = window(3, items.clone(), None);
        assert_eq!(from, 3);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].v, tag(&items[1]));
        assert_eq!(text(&sent[1]), "b");
    }

    #[test]
    fn nothing_new_sends_nothing_and_new_items_go_alone() {
        let items = vec![message(0, "a"), message(1, "b")];
        let since = holding(0, &items);
        assert_eq!(window(0, items.clone(), Some(&since)), (2, vec![]));
        let mut more = items;
        more.push(message(2, "c"));
        let (from, sent) = window(0, more, Some(&since));
        assert_eq!(from, 2);
        assert_eq!(sent.len(), 1);
        assert_eq!(text(&sent[0]), "c");
    }

    #[test]
    fn a_growing_reply_sends_what_follows_the_text_held() {
        let since = holding(0, &[message(0, "ask"), message(1, "你好")]);
        let now = vec![message(0, "ask"), message(1, "你好，世界")];
        let (from, sent) = window(0, now.clone(), Some(&since));
        assert_eq!(from, 1);
        assert_eq!(
            sent,
            [pb::Item {
                index: 1,
                v: tag(&now[1]),
                kind: Some(pb::item::Kind::Append(pb::Append {
                    text: "，世界".into()
                })),
                ..Default::default()
            }]
        );
        // Grown and more after it: only the first is an append.
        let mut later = now;
        later.push(message(2, "next"));
        let (_, sent) = window(0, later, Some(&since));
        assert_eq!(appended(&sent[0]), Some("，世界"));
        assert_eq!(appended(&sent[1]), None);
        assert_eq!(text(&sent[1]), "next");
    }

    #[test]
    fn append_never_splits_a_character() {
        // The client holds "你" and the first byte of "中": no such text was ever sent.
        let mut since = holding(0, &[message(0, "你中")]);
        since.length = "你".len() + 1;
        let sent = window(0, vec![message(0, "你中文")], Some(&since)).1;
        assert_eq!(appended(&sent[0]), None);
        assert_eq!(text(&sent[0]), "你中文");
        // Its second byte too.
        since.length = "你".len() + 2;
        let sent = window(0, vec![message(0, "你中文")], Some(&since)).1;
        assert_eq!(appended(&sent[0]), None);
        assert_eq!(text(&sent[0]), "你中文");
    }

    #[test]
    fn a_reply_rewritten_or_changed_beside_its_text_is_sent_whole() {
        let since = holding(0, &[message(0, "draft")]);
        let rewritten = vec![message(0, "final")];
        assert_eq!(text(&window(0, rewritten, Some(&since)).1[0]), "final");
        let mut forkable = message(0, "draft more");
        fork(&mut forkable);
        let sent = window(0, vec![forkable], Some(&since)).1;
        assert_eq!(appended(&sent[0]), None);
        assert_eq!(text(&sent[0]), "draft more");
        // A length off a character boundary, or past the text, is no prefix.
        let mut odd = holding(0, &[message(0, "é")]);
        odd.length = 1;
        assert_eq!(
            text(&window(0, vec![message(0, "éé")], Some(&odd)).1[0]),
            "éé"
        );
        odd.length = 9;
        assert_eq!(
            text(&window(0, vec![message(0, "éé")], Some(&odd)).1[0]),
            "éé"
        );
    }

    #[test]
    fn a_change_earlier_resends_from_it_and_windows_may_move() {
        let items: Vec<_> = (0..4).map(|i| message(i, &i.to_string())).collect();
        let since = holding(0, &items);
        let mut changed = items.clone();
        fork(&mut changed[1]);
        let (from, sent) = window(0, changed, Some(&since));
        assert_eq!((from, sent.len()), (1, 3));
        // The window slid on: what it still shares is held.
        let mut slid = items[2..].to_vec();
        slid.push(message(4, "4"));
        assert_eq!(window(2, slid, Some(&since)).0, 4);
        // It starts before what the client holds: all of it is sent.
        let held = holding(2, &items[2..]);
        assert_eq!(window(0, items.clone(), Some(&held)).0, 0);
        // An item gone from the end: the client keeps only what precedes the change.
        assert_eq!(window(0, items[..3].to_vec(), Some(&since)), (3, vec![]));
    }

    #[test]
    fn since_converts_from_protobuf() {
        let since = Since::from(pb::Since {
            start: 3,
            tags: vec!["a".into()],
            length: 7,
        });
        assert_eq!(
            since,
            Since {
                start: 3,
                tags: vec!["a".into()],
                length: 7
            }
        );
    }
}
