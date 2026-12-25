use lattice_pack_sdk::testing::MemoryHost;
use serde_json::Value;

use super::*;

const START: u64 = 1_800_000_000_000;

fn minute(at_ms: u64) -> u64 {
    at_ms / MINUTE_MS
}

fn call(host: &MemoryHost, now_ms: u64, action: &str, input: Value) -> PackResult<Value> {
    let mut request = host.request(action, input);
    request.now_ms = now_ms;
    host.check_request(&request)?;
    let outcome = AmbientProactive.invoke(host, &request)?;
    host.check_result(&request, &outcome)?;
    Ok(outcome.output)
}

fn steady(now_ms: u64, minutes: u64, quiet: u64) -> Value {
    let last = minute(now_ms) - quiet;
    (0..minutes)
        .map(|back| json!({"minute": last - back, "inputs": 40, "switches": 0}))
        .collect()
}

fn wandering(now_ms: u64) -> Value {
    (0..4)
        .map(|back| json!({"minute": minute(now_ms) - back, "inputs": 5, "switches": 2}))
        .collect()
}

fn look(host: &MemoryHost, now_ms: u64, activity: &Value, kinds: &[&str]) -> PackResult<Value> {
    let candidates: Value = kinds
        .iter()
        .enumerate()
        .map(|(place, kind)| json!({"id": format!("{kind}-{place}-{now_ms}"), "kind": kind}))
        .collect();
    call(
        host,
        now_ms,
        "consider",
        json!({"activity": activity, "candidates": candidates}),
    )
}

#[test]
fn concentrated_work_is_never_interrupted() -> PackResult<()> {
    let host = MemoryHost::for_pack::<AmbientProactive>()?;
    for minutes in 15..120 {
        let seen = look(&host, START, &steady(START, minutes, 0), &["review"])?;
        assert_eq!(
            (&seen["moment"], &seen["card"]),
            (&json!("focused"), &Value::Null)
        );
        assert_eq!(seen["focus_minutes"], minutes);
    }
    let beginning = look(&host, START, &steady(START, 6, 0), &["review"])?;
    assert_eq!(beginning["moment"], "settling");
    assert_eq!(beginning["held_back"], "moment");
    Ok(())
}

#[test]
fn a_card_waits_for_a_pause_or_for_moving_about() -> PackResult<()> {
    let host = MemoryHost::for_pack::<AmbientProactive>()?;
    let pause = look(&host, START, &steady(START, 40, 3), &["review"])?;
    assert_eq!(pause["moment"], "pause");
    assert_eq!(pause["card"]["kind"], "review");
    let later = START + HOUR_MS;
    let between = look(&host, later, &wandering(later), &["review"])?;
    assert_eq!(between["moment"], "between");
    assert_eq!(between["card"]["number"], 1);
    let gone = look(&host, later, &steady(later, 40, 12), &["review"])?;
    assert_eq!(gone["moment"], "away");
    Ok(())
}

#[test]
fn a_day_of_asking_every_minute_shows_at_most_two_cards_an_hour() -> PackResult<()> {
    let host = MemoryHost::for_pack::<AmbientProactive>()?;
    let mut shown = Vec::new();
    for step in 0..24 * 60 {
        let now = START + step * MINUTE_MS;
        let kind = format!("kind-{step}");
        if !look(&host, now, &wandering(now), &[&kind])?["card"].is_null() {
            shown.push(now);
        }
    }
    assert_eq!(shown.len(), 48);
    for three in shown.windows(3) {
        assert!(three[2] - three[0] >= HOUR_MS);
    }
    for two in shown.windows(2) {
        assert!(two[1] - two[0] >= BETWEEN_CARDS_MS);
    }
    Ok(())
}

#[test]
fn a_card_that_was_turned_away_stays_away_for_a_week() -> PackResult<()> {
    let host = MemoryHost::for_pack::<AmbientProactive>()?;
    let ask = |now: u64| {
        call(
            &host,
            now,
            "consider",
            json!({"activity": wandering(now), "candidates": [{"id": "review", "kind": "review"}]}),
        )
    };
    assert_eq!(ask(START)?["card"]["number"], 0);
    let no = json!({"number": 0, "opened": false});
    assert_eq!(call(&host, START, "answer", no.clone())?["kept"], true);
    assert_eq!(call(&host, START, "answer", no)?["kept"], false);
    assert_eq!(ask(START + 6 * DAY_MS)?["held_back"], "nothing");
    assert_eq!(ask(START + 7 * DAY_MS)?["card"]["number"], 1);
    Ok(())
}

#[test]
fn a_kind_that_nobody_opens_rests_and_a_welcome_kind_comes_first() -> PackResult<()> {
    let host = MemoryHost::for_pack::<AmbientProactive>()?;
    let mut now = START;
    for _ in 0..IGNORED_IN_A_ROW {
        assert_eq!(
            look(&host, now, &wandering(now), &["news"])?["card"]["kind"],
            "news"
        );
        now += HOUR_MS;
    }
    assert_eq!(
        look(&host, now, &wandering(now), &["news"])?["held_back"],
        "nothing"
    );
    let shown = look(&host, now, &wandering(now), &["review"])?;
    let number = shown["card"]["number"].clone();
    call(
        &host,
        now,
        "answer",
        json!({"number": number, "opened": true}),
    )?;
    now += HOUR_MS;
    let next = look(&host, now, &wandering(now), &["other", "review"])?;
    assert_eq!(next["card"]["kind"], "review");
    let rested = START + 2 * HOUR_MS + REST_MS;
    assert_eq!(
        look(&host, rested, &wandering(rested), &["news"])?["card"]["kind"],
        "news"
    );
    Ok(())
}

#[test]
fn the_target_is_judged_only_after_thirty_days() -> PackResult<()> {
    for (every, verdict) in [(2, "keep"), (5, "remove")] {
        let host = MemoryHost::for_pack::<AmbientProactive>()?;
        for day in 0..45_u64 {
            let now = START + day * DAY_MS;
            let kind = format!("kind-{day}");
            let shown = look(&host, now, &wandering(now), &[&kind])?;
            let number = shown["card"]["number"].clone();
            call(
                &host,
                now,
                "answer",
                json!({"number": number, "opened": day % every == 0}),
            )?;
            let judged = call(&host, now, "acceptance", json!({}))?;
            let expected = if day < 30 { "measuring" } else { verdict };
            assert_eq!(judged["verdict"], expected, "day {day}");
        }
    }
    Ok(())
}
