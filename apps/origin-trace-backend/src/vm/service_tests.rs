//! The analysis worker: one run for one state of the stores, shared by its
//! callers, published when they left, and none of it left after a clear. A
//! test holds a run that has begun, so it decides when the run ends.
use super::super::progress::Phase;
use super::*;
use std::io::Write;

struct Fixture {
    root: tempfile::TempDir,
    service: Arc<Service>,
}

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(50);

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("manifest.jsonl"), "").unwrap();
        std::fs::write(root.path().join("events.jsonl"), "").unwrap();
        let service = Service::new(root.path().to_owned(), root.path().join("events.jsonl"));
        Self {
            root,
            service: Arc::new(service),
        }
    }
    /// Appends a line, which gives the store another digest.
    fn append(&self) {
        std::fs::OpenOptions::new()
            .append(true)
            .open(self.root.path().join("events.jsonl"))
            .unwrap()
            .write_all(b"{}\n")
            .unwrap();
    }
    fn call(&self, wait: Duration) -> tokio::task::JoinHandle<Result<Answer>> {
        let service = self.service.clone();
        tokio::spawn(async move { service.documents(wait).await })
    }
    fn runs(&self) -> u64 {
        self.service.0.lock().begun
    }
    /// Lets the worker begin the run it is held in.
    async fn running(&self) {
        for _ in 0..6000 {
            if self
                .service
                .0
                .lock()
                .running
                .as_ref()
                .is_some_and(|run| run.inputs.is_some())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no run began");
    }
    fn events_digest(&self) -> String {
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            std::fs::read(self.root.path().join("events.jsonl")).unwrap(),
        ))
    }
}

fn ready(answer: Result<Answer>) -> Arc<Published> {
    match answer {
        Ok(Answer::Ready(documents)) => documents,
        Ok(Answer::Earlier(..)) => panic!("of an earlier state"),
        Ok(Answer::Running(waiting)) => panic!("{}", waiting.document()),
        Err(error) => panic!("{error}"),
    }
}
fn waiting(answer: Result<Answer>) -> Value {
    match answer {
        Ok(Answer::Running(waiting)) => waiting.document(),
        Ok(Answer::Ready(_) | Answer::Earlier(..)) => panic!("the run was held"),
        Err(error) => panic!("{error}"),
    }
}
/// The documents, and the time in milliseconds up to which they hold.
fn earlier(answer: Result<Answer>) -> (Arc<Published>, u64) {
    match answer {
        Ok(Answer::Earlier(documents, up_to_ms)) => (documents, up_to_ms),
        Ok(Answer::Ready(_)) => panic!("the run was held"),
        Ok(Answer::Running(waiting)) => panic!("{}", waiting.document()),
        Err(error) => panic!("{error}"),
    }
}
fn events_of(documents: &Published) -> String {
    documents.analysis.head()["inputs"]["event_store_digest"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn callers_of_one_state_share_one_run() {
    let fixture = Fixture::new();
    let held = fixture.service.hold();
    let first = fixture.call(LONG);
    fixture.running().await;
    let others = (0..12).map(|_| fixture.call(LONG)).collect::<Vec<_>>();
    tokio::time::sleep(SHORT).await;
    drop(held);
    let documents = ready(first.await.unwrap());
    for other in others {
        assert!(Arc::ptr_eq(&documents, &ready(other.await.unwrap())));
    }
    assert!(Arc::ptr_eq(
        &documents,
        &ready(fixture.call(Duration::ZERO).await.unwrap())
    ));
    assert_eq!(fixture.runs(), 1);
}

#[tokio::test]
async fn a_run_every_caller_left_is_published_for_the_next_call() {
    let fixture = Fixture::new();
    let held = fixture.service.hold();
    // One caller gives up on its own, one asks for less than the run takes.
    let gone = fixture.call(LONG);
    fixture.running().await;
    gone.abort();
    let document = waiting(fixture.call(SHORT).await.unwrap());
    assert_eq!(document["status"], "running");
    let sentence = document["next_step"].as_str().unwrap();
    assert!(
        sentence.starts_with("The session is being analyzed"),
        "{sentence}"
    );
    drop(held);
    let mut finished = fixture.service.0.finished.subscribe();
    tokio::time::timeout(LONG, finished.wait_for(|ended| *ended == 1))
        .await
        .unwrap()
        .unwrap();
    ready(fixture.call(Duration::ZERO).await.unwrap());
    assert_eq!(fixture.runs(), 1);
}

#[tokio::test]
async fn callers_of_a_later_state_share_the_next_run() {
    let fixture = Fixture::new();
    let held = fixture.service.hold();
    let earlier = fixture.call(LONG);
    fixture.running().await;
    fixture.append();
    let document = waiting(fixture.call(SHORT).await.unwrap());
    let sentence = document["next_step"].as_str().unwrap();
    assert!(sentence.contains("runs next"), "{sentence}");
    let later = (0..8).map(|_| fixture.call(LONG)).collect::<Vec<_>>();
    tokio::time::sleep(SHORT).await;
    drop(held);
    // The run that began before the change does not answer for what came
    // after it, whatever it still read.
    let earlier = ready(earlier.await.unwrap());
    let events = fixture.events_digest();
    for later in later {
        let later = ready(later.await.unwrap());
        assert!(!Arc::ptr_eq(&earlier, &later));
        assert_eq!(events_of(&later), events);
    }
    assert_eq!(fixture.runs(), 2);
}

/// Each of these calls waits less long than a run takes and finds the store
/// grown since the last one, so no run is ever done in time for it.
#[tokio::test]
async fn a_caller_a_growing_session_outruns_gets_the_last_analysis() {
    let fixture = Fixture::new();
    let mut finished = fixture.service.0.finished.subscribe();
    let mut held = fixture.service.hold();
    waiting(fixture.call(Duration::ZERO).await.unwrap());
    for run in 1..4 {
        fixture.running().await;
        drop(held);
        tokio::time::timeout(LONG, finished.wait_for(|ended| *ended == run))
            .await
            .unwrap()
            .unwrap();
        held = fixture.service.hold();
        let events = fixture.events_digest();
        fixture.append();
        // Every such caller gets it, not only the first.
        for _ in 0..2 {
            let (documents, _) = earlier(fixture.call(Duration::ZERO).await.unwrap());
            assert_eq!(events_of(&documents), events);
        }
    }
    drop(held);
    let documents = ready(fixture.call(LONG).await.unwrap());
    assert_eq!(events_of(&documents), fixture.events_digest());
}

/// A caller that asks again until the answer holds all that was stored when it
/// first asked gets there in a session that never stops growing, also when the
/// run had begun before it asked.
#[tokio::test]
async fn an_earlier_answer_holds_up_to_the_last_call_that_saw_its_state() {
    let fixture = Fixture::new();
    let held = fixture.service.hold();
    let first = fixture.call(LONG);
    fixture.running().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let asked = crate::validation::now_ms();
    waiting(fixture.call(Duration::ZERO).await.unwrap());
    let answered = crate::validation::now_ms();
    drop(held);
    ready(first.await.unwrap());
    tokio::time::sleep(Duration::from_millis(20)).await;
    let _held = fixture.service.hold();
    fixture.append();
    let (_, up_to_ms) = earlier(fixture.call(Duration::ZERO).await.unwrap());
    assert!((asked..=answered).contains(&up_to_ms), "{up_to_ms}");
}

#[tokio::test]
async fn a_run_that_failed_after_its_callers_left_is_told_once() {
    let fixture = Fixture::new();
    ready(fixture.call(LONG).await.unwrap());
    let store = fixture.root.path().join("events.jsonl");
    std::fs::remove_file(&store).unwrap();
    std::os::unix::fs::symlink(fixture.root.path().join("manifest.jsonl"), &store).unwrap();
    let held = fixture.service.hold();
    earlier(fixture.call(Duration::ZERO).await.unwrap());
    fixture.running().await;
    drop(held);
    let mut finished = fixture.service.0.finished.subscribe();
    tokio::time::timeout(LONG, finished.wait_for(|ended| *ended == 2))
        .await
        .unwrap()
        .unwrap();
    let _held = fixture.service.hold();
    let error = fixture.call(Duration::ZERO).await.unwrap().err();
    assert_eq!(error.expect("the failure").status, 500);
    earlier(fixture.call(Duration::ZERO).await.unwrap());
}

#[tokio::test]
async fn a_run_that_failed_answers_its_callers_and_is_not_kept() {
    let fixture = Fixture::new();
    let store = fixture.root.path().join("events.jsonl");
    std::fs::remove_file(&store).unwrap();
    std::os::unix::fs::symlink(fixture.root.path().join("manifest.jsonl"), &store).unwrap();
    for run in 1..3 {
        let error = fixture.call(LONG).await.unwrap().err().expect("a failure");
        assert_eq!(error.status, 500);
        assert_eq!(fixture.runs(), run);
    }
    std::fs::remove_file(&store).unwrap();
    std::fs::write(&store, "{}\n").unwrap();
    let documents = ready(fixture.call(LONG).await.unwrap());
    assert_eq!(events_of(&documents), fixture.events_digest());
}

#[tokio::test]
async fn a_clear_leaves_nothing_of_the_evidence_and_no_caller_without_an_answer() {
    let fixture = Fixture::new();
    fixture.append();
    ready(fixture.call(LONG).await.unwrap());
    fixture.append();
    let held = fixture.service.hold();
    let caller = fixture.call(LONG);
    fixture.running().await;
    std::fs::write(fixture.root.path().join("events.jsonl"), "").unwrap();
    fixture.service.reset();
    assert!(fixture.service.latest().is_none());
    drop(held);
    let documents = ready(caller.await.unwrap());
    assert_eq!(events_of(&documents), fixture.events_digest());
    assert_eq!(fixture.runs(), 3);
}

#[tokio::test]
async fn a_backend_that_stops_answers_who_waits() {
    let fixture = Fixture::new();
    let _held = fixture.service.hold();
    let caller = fixture.call(Duration::from_secs(60));
    fixture.running().await;
    fixture.service.close();
    let error = tokio::time::timeout(LONG, caller)
        .await
        .unwrap()
        .unwrap()
        .err()
        .expect("no answer");
    assert_eq!(error.status, 503);
    assert!(fixture.call(LONG).await.unwrap().is_err());
}

#[test]
fn a_wait_that_ran_out_says_how_far_the_analysis_is() {
    let progress = Arc::new(Progress::default());
    let told = || {
        let mut document = Waiting {
            progress: progress.clone(),
            elapsed: Duration::from_millis(1500),
            next: false,
        }
        .document();
        document["progress"]
            .as_object_mut()
            .unwrap()
            .remove("phases");
        document["progress"].take()
    };
    assert_eq!(
        told(),
        json!({"phase": "artifact_manifest", "unit": "bytes", "done": 0, "total": 0, "elapsed_ms": 1500})
    );
    progress.start(Phase::Events, 900);
    progress.reach(300).unwrap();
    assert_eq!(
        told(),
        json!({"phase": "events", "unit": "bytes", "done": 300, "total": 900, "elapsed_ms": 1500})
    );
    progress.start(Phase::Artifacts, 7);
    progress.advance().unwrap();
    assert_eq!(
        told(),
        json!({"phase": "artifacts", "unit": "artifacts", "done": 1, "total": 7, "elapsed_ms": 1500})
    );
}
