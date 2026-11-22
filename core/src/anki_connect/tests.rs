use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::server::AnkiConnectServer;
use super::*;

#[derive(Default)]
struct Recorder {
    changes: Mutex<u32>,
    shown: Mutex<Vec<String>>,
    previewed: Mutex<Vec<String>>,
}

impl AnkiConnectDelegate for Recorder {
    fn cards_changed(&self) {
        *self.changes.lock().unwrap() += 1;
    }
    fn show(&self, path: String) {
        self.shown.lock().unwrap().push(path);
    }
    fn preview(&self, card_id: String) {
        self.previewed.lock().unwrap().push(card_id);
    }
}

/// When cards in tests are added: `<!-- added: 2026-11-13T16:41:12Z -->`.
const ADDED_AT: i64 = 1_794_588_072;

fn collection(files: &[(&str, &str)]) -> (PathBuf, Arc<CardCollection>) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("amgi-ankiconnect-test-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (name, body) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let c = CardCollection::open(dir.to_string_lossy().into_owned()).unwrap();
    c.set_clock(ADDED_AT);
    (dir, c)
}

/// Send a request and parse the reply.
fn call(c: &CardCollection, recorder: &Recorder, request: Value) -> Value {
    serde_json::from_str(&handle(c, &request.to_string(), recorder)).unwrap()
}

const VOCAB: &str = "fields = [\"Word\", \"Reading\", \"Meaning\", \"Audio\"]\ncards = [\"Word -> Reading, Meaning, Audio\"]\n";

#[test]
fn yomitan_flow() {
    let (dir, c) = collection(&[("note-types/Vocab.toml", VOCAB), ("cards/lang/ja.md", "+++\nname = \"Japanese\"\n+++\n")]);
    let r = Recorder::default();
    // Yomitan sends version 2: results come back bare.
    let v2 = |action: &str, params: Value| call(&c, &r, json!({ "action": action, "params": params, "version": 2 }));

    assert_eq!(v2("version", json!({})), json!(6));
    assert_eq!(v2("deckNames", json!({})), json!(["lang", "lang::ja"]));
    assert_eq!(v2("modelNames", json!({})), json!(["Vocab", "Basic", "Cloze"]));
    assert_eq!(v2("modelFieldNames", json!({ "modelName": "Vocab" })), json!(["Word", "Reading", "Meaning", "Audio"]));
    assert_eq!(v2("modelFieldNames", json!({ "modelName": "Nope" })), json!({ "result": null, "error": "model was not found: Nope" }));

    let note = json!({
        "deckName": "lang::ja",
        "modelName": "Vocab",
        "fields": {
            "word": "日本",
            "Reading": "<ruby>日本<rt>にほん</rt></ruby>",
            "Meaning": "<div><ol><li>Japan</li><li>a <b>country</b></li></ol></div>",
            "Audio": "[sound:nihon.mp3]",
        },
        "tags": ["yomitan"],
        "options": { "allowDuplicate": false, "duplicateScope": "collection" },
    });
    assert_eq!(v2("canAddNotesWithErrorDetail", json!({ "notes": [note] })), json!([{ "canAdd": true }]));
    assert_eq!(v2("storeMediaFile", json!({ "filename": "nihon.mp3", "data": "c291bmQ=" })), json!("nihon.mp3"));
    assert_eq!(fs::read(dir.join("media/nihon.mp3")).unwrap(), b"sound");
    // Nothing's added until then.
    assert_eq!(*r.changes.lock().unwrap(), 0);

    let id = v2("addNote", json!({ "note": note }));
    assert!(id.as_i64().unwrap() > 0);
    assert_eq!(*r.changes.lock().unwrap(), 1);
    assert_eq!(
        fs::read_to_string(dir.join("cards/lang/ja.md")).unwrap(),
        "+++\nname = \"Japanese\"\n+++\n\n@Vocab\nWord: 日本\nReading: 日本（にほん）\nMeaning: - Japan\n- a **country**\nAudio: ![](@/media/nihon.mp3)\n#yomitan\n<!-- added: 2026-11-13T16:41:12Z -->\n"
    );
    // As in Anki, the id is when it was added, in milliseconds.
    assert_eq!(id, json!(ADDED_AT * 1000));

    // Yomitan's duplicate search, alone and as it batches several.
    assert_eq!(v2("findNotes", json!({ "query": "\"deck:lang::ja\" \"word:日本\"" })), json!([id]));
    assert_eq!(v2("findNotes", json!({ "query": "\"word:日\"" })), json!([]));
    let union = v2(
        "multi",
        json!({ "actions": [
            { "action": "findNotes", "params": { "query": format!("nid:{id} (\"word:日本\")") } },
            { "action": "findNotes", "params": { "query": "(\"word:日本\") or (\"word:中国\")" } },
            { "action": "findNotes", "params": { "query": "deck:lang -tag:yomitan" } },
        ] }),
    );
    assert_eq!(union, json!([[id], [id], []]));
    assert_eq!(
        v2("canAddNotesWithErrorDetail", json!({ "notes": [note] })),
        json!([{ "canAdd": false, "error": "cannot create note because it is a duplicate" }])
    );
    // In another deck, a duplicate only counts when the whole collection is checked.
    let mut elsewhere = note.clone();
    elsewhere["deckName"] = json!("other");
    elsewhere["options"]["duplicateScope"] = json!("deck");
    assert_eq!(v2("canAddNotes", json!({ "notes": [elsewhere] })), json!([false]));
    elsewhere["options"]["allowDuplicate"] = json!(true);
    // amgi still won't have two cards with one front.
    let detail = v2("canAddNotesWithErrorDetail", json!({ "notes": [elsewhere] }));
    assert!(detail[0]["error"].as_str().unwrap().contains("already in cards/lang/ja.md:5"));

    let info = v2("notesInfo", json!({ "notes": [id, 1] }));
    assert_eq!(info[0]["modelName"], "Vocab");
    assert_eq!(info[0]["fields"]["Reading"], json!({ "value": "日本（にほん）", "order": 1 }));
    assert_eq!(info[0]["tags"], json!(["yomitan"]));
    assert_eq!(info[1], json!({}));
    let card = info[0]["cards"][0].clone();
    let cards = v2("cardsInfo", json!({ "cards": [card] }));
    assert_eq!((cards[0]["note"].clone(), cards[0]["queue"].clone(), cards[0]["deckName"].clone()), (json!(id), json!(0), json!("lang::ja")));

    assert_eq!(v2("suspend", json!({ "cards": [card] })), json!(true));
    assert!(fs::read_to_string(dir.join("cards/lang/ja.md")).unwrap().contains("#yomitan #suspended"));
    assert_eq!(v2("areSuspended", json!({ "cards": [card, 1] })), json!([true, null]));
    assert_eq!(v2("findCards", json!({ "query": "is:suspended" })), json!([card]));

    assert_eq!(v2("guiEditNote", json!({ "note": id })), json!(null));
    assert_eq!(*r.shown.lock().unwrap(), ["cards/lang/ja.md"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn basic_and_cloze() {
    let (dir, c) = collection(&[]);
    let r = Recorder::default();
    let add = |model: &str, fields: Value| {
        call(&c, &r, json!({ "action": "addNote", "version": 6, "params": { "note": {
            "deckName": "Geography", "modelName": model, "fields": fields,
            "picture": [{ "filename": "map.png", "data": "cG5n", "fields": ["Back"] }],
        } } }))
    };
    let basic = add("Basic", json!({ "Front": "Capital of France?", "Back": "Paris" }));
    assert!(basic["result"].is_i64(), "{basic}");
    let cloze = add("Cloze", json!({ "Text": "The capital of {{c1::Italy}} is {{c2::Rome::city}}." }));
    assert!(cloze["result"].is_i64(), "{cloze}");
    assert_eq!(
        fs::read_to_string(dir.join("cards/Geography.md")).unwrap(),
        "Q: Capital of France?\nA: Paris![](@/media/map.png)\n<!-- added: 2026-11-13T16:41:12Z -->\n\nC: The capital of [Italy] is [Rome|city].\n<!-- added: 2026-11-13T16:41:12Z -->\n"
    );
    assert_eq!(
        add("Cloze", json!({ "Text": "x", "Back Extra": "y" })),
        json!({ "result": null, "error": "amgi's clozes have no Back Extra; leave it empty" })
    );
    assert_eq!(add("Basic", json!({ "Back": "x" }))["error"], "cannot create note because it is empty");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_tag_and_delete() {
    let deck = "+++\ntags = [\"geo\"]\n+++\n\nQ: Capital of France?\nA: [=Paris]\n#europe\n\nC: The capital of [Italy] is [Rome].\n\n@Vocab\nWord: agua\nMeaning: water\n\nQ: Last?\nA: yes\n";
    let (dir, c) = collection(&[("note-types/Vocab.toml", VOCAB), ("cards/Geo.md", deck)]);
    let r = Recorder::default();
    let v6 = |action: &str, params: Value| call(&c, &r, json!({ "action": action, "params": params, "version": 6 }));
    let file = || fs::read_to_string(dir.join("cards/Geo.md")).unwrap();
    let note = |query: &str| v6("findNotes", json!({ "query": query }))["result"][0].as_i64().unwrap();
    let card = |query: &str| v6("findCards", json!({ "query": query }))["result"][0].clone();

    // A changed front keeps its history, its typed answer and its tags.
    let france = note("front:capital*");
    let old = c.cards(StudyScope::All)[0].id.clone();
    c.answer(old, crate::Rating::Good, None).unwrap();
    let ok = json!({ "result": null, "error": null });
    assert_eq!(v6("updateNoteFields", json!({ "note": { "id": france, "fields": { "Front": "Capital of <b>France</b>?" } } })), ok);
    assert!(file().contains("\n\nQ: Capital of **France**?\nA: [=Paris]\n#europe\n\nC: "), "{}", file());
    assert_eq!(v6("cardsInfo", json!({ "cards": [card("front:*France*")] }))["result"][0]["reps"], 1);
    // Back fields keep the id; media goes at the end of its field.
    let water = note("word:agua");
    let update = json!({ "note": { "id": water, "fields": { "meaning": "water, <i>still</i>" },
        "audio": [{ "filename": "agua.mp3", "data": "c291bmQ=", "fields": ["Audio"] }] } });
    assert_eq!(v6("updateNoteFields", update), ok);
    assert!(file().contains("@Vocab\nWord: agua\nMeaning: water, *still*\nAudio: ![](@/media/agua.mp3)\n\nQ: Last?"), "{}", file());
    assert_eq!(note("word:agua"), water);
    // A cloze's text arrives with Anki's gaps.
    let italy = note("text:*Italy*");
    assert_eq!(v6("updateNote", json!({ "note": { "id": italy, "fields": { "Text": "{{c1::Rome}} is in {{c2::Italy}}." } } })), ok);
    assert!(file().contains("\n\nC: [Rome] is in [Italy].\n\n@Vocab"), "{}", file());

    // Tags: front matter tags stay, as does #suspended.
    let france = note("front:*France*");
    assert_eq!(v6("addTags", json!({ "notes": [france, water], "tags": "capital  city" })), ok);
    assert_eq!(v6("getNoteTags", json!({ "note": france }))["result"], json!(["geo", "europe", "capital", "city"]));
    assert_eq!(v6("removeTags", json!({ "notes": [france], "tags": "CITY europe geo" })), ok);
    assert_eq!(v6("getNoteTags", json!({ "note": france }))["result"], json!(["geo", "capital"]));
    v6("suspend", json!({ "cards": [card("word:agua")] }));
    assert_eq!(v6("updateNoteTags", json!({ "note": water, "tags": ["new"] })), ok);
    assert_eq!(v6("getNoteTags", json!({ "note": water }))["result"], json!(["geo", "suspended", "new"]));
    assert!(file().contains("Audio: ![](@/media/agua.mp3)\n#suspended #new\n"), "{}", file());

    // Deleting takes the blank line that set the note apart.
    let last = note("front:last*");
    assert_eq!(v6("deleteNotes", json!({ "notes": [water, last] })), ok);
    assert!(file().ends_with("\n\nC: [Rome] is in [Italy].\n"), "{}", file());
    assert_eq!(v6("deleteNotes", json!({ "notes": [water] }))["error"], format!("note was not found: {water}"));
    assert_eq!(*r.changes.lock().unwrap(), 8);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sees_edits_made_in_the_files() {
    let (dir, c) = collection(&[("cards/Geo.md", "Q: Capital of France?\nA: Paris\n")]);
    let r = Recorder::default();
    let note = json!({ "deckName": "Geo", "modelName": "Basic", "fields": { "Front": "Capital of France?", "Back": "Paris" } });
    let can_add = || call(&c, &r, json!({ "action": "canAddNotes", "version": 6, "params": { "notes": [note] } }))["result"][0].clone();
    assert_eq!(can_add(), false);
    // Removed in an editor, without the app reloading.
    fs::write(dir.join("cards/Geo.md"), "").unwrap();
    assert_eq!(can_add(), true);
    assert_eq!(*r.changes.lock().unwrap(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn errors_and_versions() {
    let (dir, c) = collection(&[]);
    let r = Recorder::default();
    assert_eq!(call(&c, &r, json!({ "action": "version", "version": 6 })), json!({ "result": 6, "error": null }));
    assert_eq!(call(&c, &r, json!({ "action": "nope", "version": 6 })), json!({ "result": null, "error": "unsupported action" }));
    assert_eq!(call(&c, &r, json!({ "action": "findNotes", "params": { "query": "rated:1" } }))["error"], "amgi can't search rated:");
    assert_eq!(
        call(&c, &r, json!({ "action": "storeMediaFile", "params": { "filename": "../x", "data": "" } }))["error"],
        "invalid media file name: ../x"
    );
    assert_eq!(
        call(&c, &r, json!({ "action": "apiReflect", "params": { "scopes": ["actions"], "actions": ["addNote", "createDeck"] } })),
        json!({ "scopes": ["actions"], "actions": ["addNote"] })
    );
    assert_eq!(handle(&c, "not json", &r), r#"{"error":"invalid request: expected ident at line 1 column 2","result":null}"#);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn server_round_trip() {
    let (dir, c) = collection(&[]);
    let server = AnkiConnectServer::start(c, 0, Arc::new(Recorder::default())).unwrap();
    let send = |origin: &str| {
        let body = r#"{"action":"version","version":6}"#;
        let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        write!(stream, "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    };
    let ok = send("chrome-extension://abc");
    assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
    assert!(ok.contains("Access-Control-Allow-Origin: chrome-extension://abc\r\n"));
    assert!(ok.ends_with(r#"{"error":null,"result":6}"#));
    assert!(send("https://example.com").starts_with("HTTP/1.1 403 Forbidden"));

    let port = server.port();
    server.stop();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn yomitan_images() {
    let (dir, c) = collection(&[]);
    let r = Recorder::default();
    // A dictionary image as Yomitan renders it for Anki, and a screenshot.
    let image = r#"a dog <a class="gloss-image-link" target="_blank" href="yomitan_dictionary_media_1.png" data-path="img/dog.png"><span class="gloss-image-container" style="width: 10em;"><span class="gloss-image-sizer" style="padding-top: 75%;"></span><span class="gloss-image-background" style="--image: url(&quot;yomitan_dictionary_media_1.png&quot;);"></span><span class="gloss-image-container-overlay"></span><img class="gloss-image" width="10" height="7.5" style="width: 100%; height: 100%;" src="yomitan_dictionary_media_1.png"></span><span class="gloss-image-link-text">Image</span></a>"#;
    let back = format!(r#"{image}<br><img src="yomitan_screenshot_1.png">"#);
    let added = call(&c, &r, json!({ "action": "addNote", "version": 6, "params": { "note": {
        "deckName": "Animals", "modelName": "Basic", "fields": { "Front": "dog", "Back": back } } } }));
    assert!(added["result"].is_i64(), "{added}");
    assert_eq!(
        fs::read_to_string(dir.join("cards/Animals.md")).unwrap(),
        "Q: dog\nA: a dog ![](@/media/yomitan_dictionary_media_1.png)\n![](@/media/yomitan_screenshot_1.png)\n<!-- added: 2026-11-13T16:41:12Z -->\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn yomitan_details_fold() {
    let (dir, c) = collection(&[]);
    let r = Recorder::default();
    let back = "<div>a pet</div><details><summary>Other meanings</summary><ul><li>to follow</li></ul></details>";
    let added = call(&c, &r, json!({ "action": "addNote", "version": 6, "params": { "note": {
        "deckName": "Animals", "modelName": "Basic", "fields": { "Front": "dog", "Back": back } } } }));
    assert!(added["result"].is_i64(), "{added}");
    let file = fs::read_to_string(dir.join("cards/Animals.md")).unwrap();
    assert_eq!(
        file,
        "Q: dog\nA: a pet\n> [!note]- Other meanings\n> - to follow\n<!-- added: 2026-11-13T16:41:12Z -->\n"
    );
    assert_eq!(crate::parser::parse(&file).cards[0].back, "a pet\n> [!note]- Other meanings\n> - to follow");

    // A list item's indented lines stay indented in the file and the card.
    let back = "<ul><li><div>to run</div><div>He runs every morning.</div></li></ul>";
    let added = call(&c, &r, json!({ "action": "addNote", "version": 6, "params": { "note": {
        "deckName": "Animals", "modelName": "Basic", "fields": { "Front": "run", "Back": back } } } }));
    assert!(added["result"].is_i64(), "{added}");
    let file = fs::read_to_string(dir.join("cards/Animals.md")).unwrap();
    assert!(file.contains("Q: run\nA: - to run\n  He runs every morning.\n"), "{file}");
    assert_eq!(crate::parser::parse(&file).cards[1].back, "- to run\n  He runs every morning.");
    fs::remove_dir_all(dir).unwrap();
}

/// asbplayer's "update last card": it finds the notes added today, takes the largest
/// id as the newest, and adds its screenshot to that note.
#[test]
fn asbplayer_updates_the_last_card() {
    const SENTENCE: &str = "fields = [\"Word\", \"Meaning\", \"Picture\"]\ncards = [\"Word -> Meaning, Picture\"]\n";
    let (dir, c) = collection(&[
        ("note-types/Sentence.toml", SENTENCE),
        ("cards/Words.md", "@Sentence\nWord: hand\nMeaning: written in an editor\n"),
    ]);
    let r = Recorder::default();
    let v6 = |action: &str, params: Value| call(&c, &r, json!({ "action": action, "params": params, "version": 6 }))["result"].clone();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let add = |word: &str| {
        v6("addNote", json!({ "note": { "deckName": "Words", "modelName": "Sentence", "fields": { "Word": word, "Meaning": "m" } } }))
    };
    c.set_clock(now);
    let first = add("river");
    c.set_clock(now + 60);
    let last = add("bridge");

    let mut found: Vec<i64> = serde_json::from_value(v6("findNotes", json!({ "query": "added:1" }))).unwrap();
    found.sort();
    assert_eq!(found, [first.as_i64().unwrap(), last.as_i64().unwrap()]);
    let id = found[found.len() - 1];

    assert_eq!(v6("storeMediaFile", json!({ "filename": "shot.jpeg", "data": "anBn", "deleteExisting": false })), json!("shot.jpeg"));
    assert_eq!(v6("notesInfo", json!({ "notes": [id] }))[0]["fields"]["Word"]["value"], "bridge");
    let update = json!({ "note": {
        "id": id, "deckName": "Words", "modelName": "Sentence",
        "fields": { "Picture": "<img src=\"shot.jpeg\">" }, "options": { "allowDuplicate": true },
    } });
    assert_eq!(call(&c, &r, json!({ "action": "updateNoteFields", "params": update, "version": 6 }))["error"], Value::Null);
    assert_eq!(call(&c, &r, json!({ "action": "addTags", "params": { "notes": [id], "tags": "video" }, "version": 6 }))["error"], Value::Null);
    assert_eq!(v6("guiBrowse", json!({ "query": format!("nid:{id}") })).as_array().map(Vec::len), Some(1));
    // The note's card is previewed in the app.
    let previewed = r.previewed.lock().unwrap().clone();
    assert_eq!(previewed.len(), 1);
    assert_eq!(c.preview_card(previewed[0].clone()).unwrap().map(|card| card.front), Some("bridge".into()));
    assert_eq!(c.preview_card("missing".into()).unwrap(), None);

    let text = fs::read_to_string(dir.join("cards/Words.md")).unwrap();
    let added = crate::meta::format_time(now + 60, 0);
    assert!(text.ends_with(&format!("Word: bridge\nMeaning: m\nPicture: ![](@/media/shot.jpeg)\n#video\n<!-- added: {added} -->\n")), "{text}");
    // The note keeps its id, and the one written by hand was never a candidate.
    assert_eq!(v6("findNotes", json!({ "query": "word:bridge" })), json!([id]));
    assert_eq!(v6("findNotes", json!({ "query": "added:1 word:hand" })), json!([]));
    fs::remove_dir_all(dir).unwrap();
}
