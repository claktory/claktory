//! `person`: acting as the person on a test Claktory, a sandbox or Claktory
//! Dev, the same way on both: message an agent, answer what it asks, send
//! any request. A sandbox lets it in as the person; Claktory Dev as its test
//! person, which may do less, and says so in its refusals, given here as
//! they come.

use serde_json::{Value, json};

use crate::driver::{Connection, Target};
use crate::{Args, Failure, Outcome};

pub async fn run(args: &[String]) -> Outcome {
    let args = Args::parse(args, &["--to", "--secs", "--comment"], &["--wait"])?;
    let usage = || Failure::usage(format!("person INSTANCE send|cards|answer|request …\n\n{}", crate::USAGE));
    let (Some(instance), Some(what)) = (args.rest.first(), args.rest.get(1)) else { return Err(usage()) };
    let target = Target::find(instance)?;
    let mut connection = Connection::open(&target).await?;
    let mut answer = match what.as_str() {
        "send" => {
            let (Some(agent), Some(text)) = (args.value("--to"), args.rest.get(2)) else {
                return Err(Failure::usage("person INSTANCE send --to AGENT TEXT"));
            };
            if args.flag("--wait") {
                crate::ask_on(&mut connection, &target, agent, text, args.secs(60)?).await?
            } else {
                let agent_id = crate::agent_id(&connection, &target, agent)?;
                connection.request("SendMessage", &json!({ "agent_id": agent_id, "text": text })).await?;
                json!({ "sent_to": agent_id })
            }
        }
        "cards" => json!({ "cards": cards(&mut connection).await? }),
        "answer" => {
            let (Some(card), Some(how)) = (args.rest.get(2), args.rest.get(3)) else {
                return Err(Failure::usage("person INSTANCE answer CARD approve|dismiss|TEXT"));
            };
            let (agent, seq) = card
                .rsplit_once(':')
                .and_then(|(agent, seq)| Some((agent, seq.parse::<u64>().ok()?)))
                .ok_or_else(|| Failure::usage(format!("A card is AGENT:SEQ, as `person {instance} cards` lists them.")))?;
            let agent_id = crate::agent_id(&connection, &target, agent)?;
            let entry = entry(&mut connection, &agent_id, seq).await?;
            let (request, body) = answer_for(&agent_id, seq, &entry, how, args.value("--comment").unwrap_or(""))?;
            json!({ "answer": connection.request(request, &body).await? })
        }
        "request" => {
            let request = args.rest.get(2).ok_or_else(|| Failure::usage("person INSTANCE request REQUEST [JSON]"))?;
            let body: Value = match args.rest.get(3) {
                Some(text) => serde_json::from_str(text).map_err(|error| Failure::usage(format!("That isn't JSON: {error}")))?,
                None => json!({}),
            };
            json!({ "answer": connection.request(request, &body).await? })
        }
        _ => return Err(usage()),
    };
    answer["instance"] = json!(target.name());
    answer["as"] = json!(class(&connection.connected_as));
    Ok(answer)
}

/// Who the backend let it in as, from its Welcome's device id.
fn class(device_id: &str) -> &str {
    match device_id {
        "test-person" => "test person",
        "local" => "person",
        other => other,
    }
}

/// Every agent's cards waiting for the person, oldest first in each.
async fn cards(connection: &mut Connection) -> Result<Vec<Value>, Failure> {
    let waiting: Vec<(String, String, Vec<u64>)> = connection
        .workspace
        .agents
        .iter()
        .filter(|agent| !agent.waiting_seqs.is_empty())
        .map(|agent| (agent.id.clone(), agent.name.clone(), agent.waiting_seqs.clone()))
        .collect();
    let mut cards = Vec::new();
    for (agent_id, name, seqs) in waiting {
        for seq in seqs {
            let entry = entry(connection, &agent_id, seq).await?;
            cards.push(describe(&agent_id, &name, seq, &entry));
        }
    }
    Ok(cards)
}

/// An agent's entry `seq`, as JSON.
async fn entry(connection: &mut Connection, agent_id: &str, seq: u64) -> Result<Value, Failure> {
    let page =
        connection.request("LoadEntries", &json!({ "agent_id": agent_id, "from_seq": seq, "before_seq": seq + 1, "limit": 1 })).await?;
    page.pointer("/entry_page/entries")
        .and_then(Value::as_array)
        .and_then(|entries| entries.iter().find(|entry| entry["seq"] == seq))
        .cloned()
        .ok_or_else(|| Failure::failed(format!("{agent_id} has no entry {seq}.")))
}

/// The kinds of entries that wait for the person, as the Entry's field.
const CARD_KINDS: [&str; 9] = [
    "ask_person",
    "proposal",
    "secret_request",
    "connect_proposal",
    "device_pairing",
    "secret_approval",
    "pipe_start",
    "app_grant",
    "app_access",
];

fn kind(entry: &Value) -> Option<&'static str> {
    CARD_KINDS.into_iter().find(|kind| entry.get(*kind).is_some_and(|value| !value.is_null()))
}

/// A card as `cards` lists it: enough to answer it.
fn describe(agent_id: &str, name: &str, seq: u64, entry: &Value) -> Value {
    let kind = kind(entry);
    let mut card = json!({ "card": format!("{agent_id}:{seq}"), "agent": name, "kind": kind });
    match kind {
        Some("ask_person") => {
            let ask = &entry["ask_person"];
            card["title"] = ask["title"].clone();
            card["body"] = ask["body"].clone();
            card["wants_text"] = ask["wants_text"].clone();
            if let Some((index, step)) = current_step(ask) {
                card["step"] = json!(index);
                card["step_text"] = step["text"].clone();
            }
        }
        Some("proposal") => card["text"] = entry["proposal"]["text"].clone(),
        _ => {}
    }
    card
}

/// A procedure's step waiting now, and its index.
fn current_step(ask: &Value) -> Option<(usize, &Value)> {
    ask["steps"]
        .as_array()?
        .iter()
        .enumerate()
        .find(|(_, step)| matches!(step["state"].as_str(), None | Some("ASK_STEP_STATE_PENDING" | "ASK_STEP_STATE_UNSPECIFIED")))
}

/// The request that answers the card `entry` (agent `agent_id`'s `seq`)
/// with `how`: approve, dismiss, or words; `comment` goes with an approval
/// or a dismissal.
fn answer_for(agent_id: &str, seq: u64, entry: &Value, how: &str, comment: &str) -> Result<(&'static str, Value), Failure> {
    match kind(entry) {
        Some("ask_person") => {
            let ask = &entry["ask_person"];
            let mut body = json!({ "agent_id": agent_id, "seq": seq, "revision": ask["revision"], "from": "ASK_ANSWERED_FROM_NEEDS_YOU" });
            if ask["steps"].as_array().is_some_and(|steps| !steps.is_empty()) {
                let (step, _) = current_step(ask).ok_or_else(|| Failure::failed("That procedure has no step waiting."))?;
                body["step"] = json!(step);
                body["text"] = json!(comment);
                body["dismiss"] = match how {
                    "approve" => json!(false),
                    "dismiss" => json!(true),
                    _ => return Err(Failure::usage("A procedure's step takes approve (Done) or dismiss (Can't do this), with --comment.")),
                };
                return Ok(("AnswerAsk", body));
            }
            let wants_text = ask["wants_text"].as_bool().unwrap_or(false);
            match how {
                "approve" if wants_text => return Err(Failure::usage("This card wants a written answer: give it as TEXT.")),
                "approve" => body["text"] = json!(comment),
                "dismiss" => {
                    body["dismiss"] = json!(true);
                    body["text"] = json!(comment);
                }
                words => {
                    body["text"] = json!(words);
                    body["reply"] = json!(!wants_text);
                }
            }
            Ok(("AnswerAsk", body))
        }
        Some("proposal") => {
            let proposal = &entry["proposal"];
            let mut body = json!({ "agent_id": agent_id, "proposal_id": proposal["id"], "revision": proposal["revision"] });
            match how {
                "approve" | "dismiss" => {
                    body["approve"] = json!(how == "approve");
                    body["comment"] = json!(comment);
                }
                words => {
                    body["reply"] = json!(true);
                    body["comment"] = json!(words);
                }
            }
            Ok(("DecideProposal", body))
        }
        Some(other) => Err(Failure::usage(format!(
            "`answer` answers asks and proposals; this card is a {other}. Send its own request with `person INSTANCE request`."
        ))),
        None => Err(Failure::refused(format!("{agent_id}'s entry {seq} isn't a card waiting for the person."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(fields: Value) -> Value {
        json!({ "seq": 9, "ask_person": fields })
    }

    #[test]
    fn an_ask_is_answered_as_the_card_wants() {
        let plain = ask(json!({ "id": "a", "title": "OK?", "wants_text": false, "revision": 3, "steps": [] }));
        let (request, body) = answer_for("lea", 9, &plain, "approve", "fine").expect("approve");
        assert_eq!(request, "AnswerAsk");
        assert_eq!((body["seq"].clone(), body["text"].clone(), body["revision"].clone()), (json!(9), json!("fine"), json!(3)));
        assert!(body.get("dismiss").is_none() && body.get("reply").is_none());
        let (_, body) = answer_for("lea", 9, &plain, "dismiss", "").expect("dismiss");
        assert_eq!(body["dismiss"], true);
        let (_, body) = answer_for("lea", 9, &plain, "only on Fridays", "").expect("words");
        assert_eq!(
            (body["text"].clone(), body["reply"].clone()),
            (json!("only on Fridays"), json!(true)),
            "words on a yes/no card are a reply"
        );

        let written = ask(json!({ "id": "b", "wants_text": true, "steps": [] }));
        assert!(answer_for("lea", 9, &written, "approve", "").is_err(), "it wants words");
        let (_, body) = answer_for("lea", 9, &written, "blue", "").expect("words");
        assert_eq!((body["text"].clone(), body["reply"].clone()), (json!("blue"), json!(false)), "its answer, not a reply");
    }

    #[test]
    fn a_procedure_answers_its_current_step() {
        let steps = ask(json!({ "id": "c", "steps": [
            { "text": "Open it", "state": "ASK_STEP_STATE_DONE" },
            { "text": "Press it", "state": "ASK_STEP_STATE_PENDING" },
        ] }));
        let (_, body) = answer_for("lea", 9, &steps, "approve", "").expect("done");
        assert_eq!((body["step"].clone(), body["dismiss"].clone()), (json!(1), json!(false)));
        let (_, body) = answer_for("lea", 9, &steps, "dismiss", "no button").expect("can't");
        assert_eq!((body["step"].clone(), body["dismiss"].clone(), body["text"].clone()), (json!(1), json!(true), json!("no button")));
        assert!(answer_for("lea", 9, &steps, "some words", "").is_err());
        assert_eq!(describe("lea", "Lea", 9, &steps)["step_text"], "Press it");
    }

    #[test]
    fn a_proposal_is_decided_and_other_cards_go_by_their_own_request() {
        let proposal = json!({ "seq": 4, "proposal": { "id": "p1", "text": "Add an agent", "revision": 2 } });
        let (request, body) = answer_for("lea", 4, &proposal, "approve", "").expect("approve");
        assert_eq!((request, body["proposal_id"].clone(), body["approve"].clone()), ("DecideProposal", json!("p1"), json!(true)));
        let (_, body) = answer_for("lea", 4, &proposal, "later", "").expect("reply");
        assert_eq!((body["reply"].clone(), body["comment"].clone()), (json!(true), json!("later")));
        let secret = json!({ "seq": 5, "secret_request": { "id": "s" } });
        assert!(answer_for("lea", 5, &secret, "approve", "").is_err());
        assert!(answer_for("lea", 6, &json!({ "seq": 6, "user": { "text": "hi" } }), "approve", "").is_err(), "not a card");
    }
}
