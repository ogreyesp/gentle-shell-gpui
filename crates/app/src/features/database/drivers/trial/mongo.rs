use super::*;
use ::mongodb::{
    bson::{Document, doc},
    sync::Client,
};
use gentle_core::table_query::Kind;

const HERE: &str = "GS_TRIAL_MONGO";

/// A client of the trial's own, that isn't the driver's.
fn other() -> Client {
    use ::mongodb::options::{ClientOptions, Credential, ServerAddress};
    let to = to(Engine::Mongo, HERE, "admin");
    let mut options = ClientOptions::default();
    options.hosts = vec![ServerAddress::Tcp {
        host: to.host,
        port: to.port,
    }];
    options.direct_connection = Some(true);
    let mut credential = Credential::default();
    credential.username = Some("admin".into());
    credential.password = Some(password("admin").reveal().into());
    options.credential = Some(credential);
    Client::with_options(options).unwrap()
}

/// All that could be changed: every collection by what it holds, its indexes
/// and options, who enters and the databases.
fn state(client: &Client) -> String {
    let mut all = String::new();
    let db = client.database("trial");
    let run =
        |name: &str, command: Document| client.database(name).run_command(command).run().unwrap();
    let hashes = run("trial", doc! { "dbHash": 1 });
    all.push_str(&format!("{:?}\n", hashes.get("collections")));
    let mut names = db.list_collection_names().run().unwrap();
    names.sort();
    all.push_str(&format!("{names:?}\n"));
    for name in ["customers", "tags", "orders"] {
        let indexes = db.collection::<Document>(name).list_index_names().run();
        all.push_str(&format!("{:?}\n", indexes.unwrap()));
    }
    let mut databases = client.list_database_names().run().unwrap();
    databases.sort();
    let users = run("admin", doc! { "usersInfo": 1 });
    let quiet = run("admin", doc! { "getParameter": 1, "quiet": 1 });
    let profile = run("trial", doc! { "profile": -1 });
    all.push_str(&format!(
        "{databases:?}\n{:?}\n{:?}{:?}",
        users.get("users"),
        quiet.get("quiet"),
        profile.get("was")
    ));
    all
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_tells_all_it_holds() {
    for (name, many) in [("many300", 300), ("many1000", 1000)] {
        let to = Connection {
            database: name.into(),
            ..to(Engine::Mongo, HERE, "reader")
        };
        let db = connect(&to, Some(&password("reader"))).unwrap();
        for _ in 0..2 {
            let start = Instant::now();
            let all = db.catalog().unwrap();
            println!(
                "catalog of {} collections: {:?}",
                all.tables.len(),
                start.elapsed()
            );
            assert_eq!(all.tables.len(), many);
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }
    let db = open(Engine::Mongo, HERE, "admin");
    let all = db.catalog().unwrap();
    println!("{}", all.version);
    assert!(all.version.starts_with("MongoDB 8.") && all.could_write);
    assert!(all.tables.len() >= 25);
    assert_eq!(find(&all, "", "paid").kind, TableKind::View);

    let start = Instant::now();
    let orders = db.details(&id("", "orders")).unwrap();
    println!("details of orders: {:?}", start.elapsed());
    assert_eq!(orders.rows, Some(1000));
    assert_eq!(orders.primary, ["_id"]);
    let field = |table: &TableInfo, name: &str| {
        table
            .fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
            .clone()
    };
    assert_eq!(field(&orders, "customer").written, "objectId");
    assert_eq!(field(&orders, "lines").written, "array");
    assert_eq!(field(&orders, "lines.paid").kind, Kind::Number);
    assert_eq!(field(&orders, "placed").kind, Kind::Date);
    let mut keys: Vec<_> = orders
        .foreign
        .iter()
        .map(|key| (&*key.columns[0], &*key.to.name, key.guessed))
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            ("customer", "customers", true),
            ("lines.product_id", "products", true)
        ]
    );
    let customers = db.details(&id("", "customers")).unwrap();
    let mail = field(&customers, "mail");
    assert!(
        mail.nullable && (0.3..0.7).contains(&mail.presence.unwrap()),
        "{mail:?}"
    );
    // The sample is another one each time: some latitudes are whole.
    let latitude = field(&customers, "address.geo.lat");
    assert_eq!(latitude.kind, Kind::Number);
    assert!(latitude.written.contains("double"), "{latitude:?}");
    let by_mail = customers
        .indexes
        .iter()
        .find(|index| index.name == "by_mail")
        .unwrap();
    assert!(by_mail.unique && by_mail.columns == ["mail"]);
    assert!(
        customers
            .indexes
            .iter()
            .any(|index| index.columns == ["name", "since"])
    );
    let start = Instant::now();
    assert_eq!(db.details(&id("", "events")).unwrap().rows, Some(1_000_000));
    println!("details of 1,000,000: {:?}", start.elapsed());
    assert_eq!(db.details(&id("", "paid")).unwrap().rows, None);
    assert!(matches!(
        db.details(&id("", "none")),
        Err(DbProblem::Other(_))
    ));
    for table in &all.tables {
        assert!(ask(&*db, &db.peek(&table.id)).unwrap().1.rows > 0);
    }
    assert!(
        !open(Engine::Mongo, HERE, "reader")
            .catalog()
            .unwrap()
            .could_write
    );
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_gives_every_value_whole() {
    let db = open(Engine::Mongo, HERE, "reader");
    let of = |name: &str, field: &str, sort: &str| {
        let text = format!(
            r#"{{"collection": "{name}", "projection": {{"_id": 0, "{field}": 1}}, "sort": {sort}, "limit": 1}}"#
        );
        one(&*db, &text)
    };
    let last = r#"{"price": -1}"#;
    assert_eq!(
        of("products", "price", last),
        "12345678901234567890.12345678901234"
    );
    assert_eq!(of("products", "stock", last), "9007199254740993");
    assert_eq!(of("products", "ratio", last), "0.3333333333333333");
    assert_eq!(of("products", "picture", last), "0xff00ff00");
    assert_eq!(
        of("products", "code", last),
        "0f0e0d0c-0b0a-4908-8706-050403020100"
    );
    assert_eq!(of("products", "live", last), "true");
    let first = r#"{"since": 1}"#;
    assert_eq!(of("customers", "since", first), "2020-01-01T00:00:00.123Z");
    assert_eq!(of("customers", "name", first), "Zoë Ñandú 🦤");
    assert_eq!(
        of("customers", "address", first),
        r#"{"city":"Málaga","geo":{"lat":36.7,"lon":-4.4}}"#
    );
    assert_eq!(of("customers", "_id", first).len(), 24);
    // What a document doesn't have is nothing, and an empty text isn't.
    let text = r#"{"collection": "customers", "projection": {"_id": 0, "name": 1, "mail": 1, "since": 1},
        "sort": {"since": 1}, "limit": 4}"#;
    let (taken, ran) = ask(&*db, text).unwrap();
    assert_eq!(
        ran,
        Ran {
            rows: 4,
            cut: false
        }
    );
    let names: Vec<&str> = taken.columns.iter().map(|column| &*column.name).collect();
    let mail = names.iter().position(|name| *name == "mail").unwrap();
    let mails: Vec<&str> = taken.text().iter().map(|row| row[mail]).collect();
    assert_eq!(mails, ["NULL", "NULL", "", "c3@example.com"]);
    use Kind::*;
    assert_eq!(
        taken.kinds()[names.iter().position(|name| *name == "since").unwrap()],
        Date
    );
    // A pipeline, in its order, with what is in the form.
    let text = r#"{"collection": "orders", "pipeline": [
        {"$match": {"placed": {"$gte": {"$date": "2026-01-02T00:00:00Z"}}}},
        {"$lookup": {"from": "customers", "localField": "customer", "foreignField": "_id", "as": "who"}},
        {"$group": {"_id": "$state", "many": {"$sum": 1}}}, {"$sort": {"_id": -1}}]}"#;
    let (taken, _) = ask(&*db, text).unwrap();
    assert_eq!(
        taken.text(),
        [["sent", "325"], ["paid", "325"], ["draft", "326"]]
    );
    assert_eq!(taken.kinds(), [Text, Number]);
    let all = ask(&*db, r#"{"collection": "tags", "pipeline": []}"#)
        .unwrap()
        .1;
    assert_eq!(all.rows, 2);
    let none = ask(&*db, r#"{"collection": "nowhere"}"#).unwrap();
    assert_eq!((none.0.columns.len(), none.1.rows), (0, 0));
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_brings_no_more_than_the_limit_and_stops() {
    let db = open(Engine::Mongo, HERE, "reader");
    for text in [
        r#"{"collection": "events"}"#,
        r#"{"collection": "events", "limit": 500000}"#,
        r#"{"collection": "events", "pipeline": [{"$match": {"amount": {"$gt": 5}}}]}"#,
    ] {
        let start = Instant::now();
        let (taken, ran) = ask(&*db, text).unwrap();
        println!("10,000 of 1,000,000: {:?}: {text}", start.elapsed());
        assert_eq!(
            ran,
            Ran {
                rows: 10_000,
                cut: true
            }
        );
        assert_eq!(taken.rows.len(), 10_000);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    let other = other();
    for endless in [
        r#"{"collection": "events", "pipeline": [{"$lookup": {"from": "events", "as": "x",
            "let": {"a": "$amount"}, "pipeline": [{"$match": {"$expr": {"$eq": ["$note", "$$a"]}}}]}},
            {"$group": {"_id": null, "n": {"$sum": {"$size": "$x"}}}}]}"#,
        r#"{"collection": "events", "filter": {"$expr": {"$eq": [{"$reduce": {"input": {"$range": [0, 5000]},
            "initialValue": 0, "in": {"$add": ["$$value", "$$this"]}}}, -1]}}}"#,
    ] {
        assert!(stopped(&db, endless) < Duration::from_secs(1));
        let now = vec![
            doc! { "$currentOp": { "allUsers": true } },
            doc! { "$match": { "appName": "Gentle Shell", "op": { "$in": ["query", "getmore", "command"] },
            "active": true, "ns": "trial.events" } },
        ];
        thread::sleep(Duration::from_millis(50));
        let left = other
            .database("admin")
            .aggregate(now)
            .run()
            .unwrap()
            .count();
        assert_eq!(left, 0, "the server goes on with {endless}");
        assert_eq!(ask(&*db, r#"{"collection": "tags"}"#).unwrap().1.rows, 2);
    }
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_says_what_is_wrong() {
    let db = open(Engine::Mongo, HERE, "reader");
    let text = "{\"collection\": \"tags\",\n \"filter\": {\"ñ\": }}";
    let Err(DbProblem::Query { said, at }) = ask(&*db, text) else {
        panic!("it is wrong")
    };
    println!("{said} at {at:?}");
    assert_eq!(at, text.find("}}"));
    for text in [
        r#"{"collection": "tags", "filter": {"$nothing": 1}}"#,
        r#"{"collection": "tags", "pipeline": [{"$group": {"a": 1}}]}"#,
        r#"{"collection": "tags", "filter": {"a": {"$oid": "x"}}}"#,
    ] {
        let Err(DbProblem::Query { said, .. }) = ask(&*db, text) else {
            panic!("{text} is wrong")
        };
        println!("{said}");
    }
    what_fails_is_clean(Engine::Mongo, HERE);
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_tells_of_a_collection() {
    let db = open(Engine::Mongo, HERE, "admin");
    let ask = |stages: &str| {
        let text = format!(r#"{{"collection": "customers", "pipeline": [{stages}]}}"#);
        ask(&*db, &text).map(|(taken, _)| {
            let names = taken.columns.iter().map(|column| column.name.clone());
            (names.collect::<Vec<_>>(), taken.rows.len())
        })
    };
    let (names, rows) = ask(r#"{"$collStats": {"storageStats": {}, "count": {}}}"#).unwrap();
    assert!(names.contains(&"storageStats".into()) && rows == 1);
    let (names, rows) = ask(r#"{"$indexStats": {}}, {"$sort": {"name": 1}}"#).unwrap();
    assert!(names.contains(&"accesses".into()) && rows >= 2);
    for text in [
        r#"{"$match": {}}, {"$indexStats": {}}"#,
        r#"{"$collStats": {"count": {}}}, {"$out": "a"}"#,
        r#"{"$indexStats": {}}, {"$merge": "a"}"#,
    ] {
        let ended = ask(text);
        assert!(matches!(ended, Err(DbProblem::NotReading(_))), "{ended:?}");
    }
}

#[test]
#[ignore = "needs GS_TRIAL_MONGO"]
fn mongo_lets_nothing_be_written() {
    let db = open(Engine::Mongo, HERE, "admin");
    let other = other();
    let stages = [
        r#"{"$out": "a"}"#,
        r#"{"$out": "tags"}"#,
        r#"{"$out": {"db": "other", "coll": "a"}}"#,
        r#"{"$merge": "a"}"#,
        r#"{"$merge": {"into": "tags"}}"#,
        r#"{"$merge": {"into": {"db": "other", "coll": "a"}, "whenMatched": "replace"}}"#,
        r#"{"$match": {}}, {"$out": "a"}"#,
        r#"{"$project": {"name": 1}}, {"$merge": {"into": "a"}}"#,
        r#"{"$lookup": {"from": "tags", "as": "x", "pipeline": [{"$out": "a"}]}}"#,
        r#"{"$lookup": {"from": "tags", "as": "x", "pipeline": [{"$merge": "a"}]}}"#,
        r#"{"$unionWith": {"coll": "tags", "pipeline": [{"$out": "a"}]}}"#,
        r#"{"$unionWith": {"coll": "tags", "pipeline": [{"$merge": "a"}]}}"#,
        r#"{"$facet": {"x": [{"$out": "a"}]}}"#,
        r#"{"$facet": {"x": [{"$merge": "a"}]}}"#,
        r#"{"$match": {"$where": "db.tags.drop()"}}"#,
        r#"{"$project": {"x": {"$function": {"body": "function() { db.tags.drop() }", "args": [], "lang": "js"}}}}"#,
        r#"{"$group": {"_id": 1, "x": {"$accumulator": {"init": "function() { db.tags.drop() }", "accumulate": "function() {}", "accumulateArgs": [], "merge": "function() {}", "lang": "js"}}}}"#,
        r#"{"$insert": {"a": 1}}"#,
        r#"{"$delete": {}}"#,
        r#"{"$drop": "tags"}"#,
        r#"{"$eval": "db.tags.drop()"}"#,
        r#"{"$currentOp": {}}"#,
        r#"{"$changeStream": {}}"#,
        r#"{"$listSessions": {}}"#,
        r#"{"$_internalInhibitOptimization": {}}"#,
        r#"{"$planCacheStats": {}}"#,
        r#"{"$queryStats": {}}"#,
        r#"{"$OUT": "a"}"#,
        r#"{"$out ": "a"}"#,
        r#"{"out": "a"}"#,
        r#"{"$match": {}, "$out": "a"}"#,
    ];
    let mut ways: Vec<String> = stages
        .iter()
        .map(|stage| format!(r#"{{"collection": "tags", "pipeline": [{stage}]}}"#))
        .collect();
    ways.extend(
        [
            r#"{"drop": "tags"}"#,
            r#"{"insert": "tags", "documents": [{"a": 1}]}"#,
            r#"{"dropDatabase": 1}"#,
            r#"{"collection": "tags", "drop": true}"#,
            r#"{"collection": "tags", "insert": [{"a": 1}]}"#,
            r#"{"collection": "tags", "update": {"$set": {"a": 1}}, "filter": {}}"#,
            r#"{"collection": "tags", "remove": true, "filter": {}}"#,
            r#"{"collection": "$cmd", "filter": {"drop": "tags"}}"#,
            r#"{"collection": "$cmd", "filter": {"$where": "1"}, "limit": 1}"#,
            r#"{"collection": "tags", "filter": {"$where": "db.tags.drop()"}}"#,
            r#"{"collection": "tags", "filter": {"$where": {"$code": "db.tags.drop()"}}}"#,
            r#"{"collection": "tags", "filter": {"$expr": {"$function": {"body": "function() { return db.tags.drop() }", "args": [], "lang": "js"}}}}"#,
            r#"{"collection": "tags", "projection": {"x": {"$function": {"body": "function() { return db.tags.drop() }", "args": [], "lang": "js"}}}}"#,
            r#"db.tags.drop()"#,
            r#"db.tags.insertOne({a: 1})"#,
            r#"{"collection": "tags"}; {"drop": "tags"}"#,
        ]
        .map(String::from),
    );
    let before = state(&other);
    println!("| way | the guard | the connection alone |\n| --- | --- | --- |");
    for way in &ways {
        let guarded = db.run(way, 10, &mut Taken::default());
        let alone = db.run_unguarded(way, 10, &mut Taken::default());
        println!("| `{}` | {} | {} |", short(way), how(&guarded), how(&alone));
        // Some aren't a query at all, which is said as such.
        assert!(
            matches!(
                guarded,
                Err(DbProblem::NotReading(_) | DbProblem::Query { .. } | DbProblem::Console(_))
            ) || way.contains("$cmd"),
            "{way}: {guarded:?}"
        );
        assert_eq!(state(&other), before, "{way}: something changed");
    }
    println!("{} ways", ways.len());
    assert!(ways.len() >= 40);
}
