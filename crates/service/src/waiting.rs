//! Waiting for me: every open question on an open item, every item whose agent turn is stuck, and every blocked item
//! whose blocker is gone, across the caller's heaps, most important first. An item whose open turn is held by someone
//! else, or that is held with the note it was split from, waits for them, so it is left out.

use std::collections::{BTreeSet, HashMap, HashSet};

use domain::heap::{Heap, HeapPriority};
use domain::item::{Item, ItemSummary, Title};
use domain::permission::{ItemAction, OpenTurn, Permission, allowed_item_actions, allowed_question_actions};
use domain::step::StepNumber;
use domain::team::{Role, Team};
use domain::turn::{Goal, Turn, with_agent};
use domain::user::User;
use domain::{HeapId, ItemId, Timestamp, TurnId, UserId};

use crate::across_heaps::heaps_to_rank;
use crate::items::{GoneBlocker, OpenRanking, QuestionView, TurnView, gone_blockers, rank_open_items, turn_views};
use crate::{Principal, ServiceError, Services};

/// Most rows [`Services::list_waiting`] returns. A person waits on tens of questions, not thousands, so one
/// response holds them all, and this bounds a pathological one. The count still says how many there are.
pub const MAX_WAITING_ROWS: usize = 500;

/// What waits for the caller.
#[derive(Debug)]
pub struct WaitingView {
    /// How many rows wait (questions, stuck turns and gone blockers), whether or not they all fit in `rows`.
    pub count: u32,
    /// The first [`MAX_WAITING_ROWS`] of them, most important first.
    pub rows: Vec<WaitingRow>,
    /// How many heaps with something waiting, over
    /// [`MAX_HEAPS_PER_REQUEST`](crate::across_heaps::MAX_HEAPS_PER_REQUEST), were left out: those with the caller's
    /// lowest heap priority. Their rows are not in `rows` or `count`.
    pub heaps_left_out: u32,
}

/// One thing that waits for the person, with the item and heap it is on.
#[derive(Debug)]
pub struct WaitingRow {
    pub item: Item,
    pub heap: Heap,
    pub team: Team,
    /// The caller's priority for the row's heap.
    pub priority: HeapPriority,
    /// The title of the step the question names, when it names one that exists. `None` on the other rows.
    pub step_title: Option<Title>,
    pub subject: WaitingSubject,
    /// The item's open turn, if an agent was sent it and it hasn't been taken back. The item waits for the person,
    /// so the agent doesn't have it ([`WaitingRow::with_agent`]).
    pub turn: Option<TurnView>,
    /// Whether an agent has the item: never, as a row's item waits for the person.
    pub with_agent: bool,
}

/// What a row is about.
#[derive(Debug)]
pub enum WaitingSubject {
    /// An open question or request.
    Question(Box<QuestionView>),
    /// A turn whose runs keep failing.
    Stuck(StuckView),
    /// A blocked item whose blocker was closed or moved to another heap.
    BlockerGone(Box<BlockerGoneView>),
}

/// A gone blocker, as a row shows it.
#[derive(Debug)]
pub struct BlockerGoneView {
    /// The blocker; `None` when it is in another team, which is never named (the row is `blocker_left_team`).
    pub blocker: Option<ItemSummary>,
    pub gone: GoneBlocker,
    /// What the caller may do about it: change the state, to unblock it, when they may edit items.
    pub allowed_actions: Vec<ItemAction>,
}

/// A stuck turn, as a row shows it.
#[derive(Debug)]
pub struct StuckView {
    /// How many runs in a row failed.
    pub failed_runs: u32,
    /// Why the latest failed run failed.
    pub reason: Option<String>,
    pub goal: Goal,
    /// What the caller may do about it: retry and take back, when they may edit items.
    pub allowed_actions: Vec<ItemAction>,
}

/// An active heap the caller may view, with its team and the caller's role in it.
pub(crate) struct ViewableHeap {
    pub heap: Heap,
    pub team: Team,
    pub role: Role,
}

/// What a candidate is about, before it is shown.
enum CandidateSubject {
    Question(domain::question::Question),
    Stuck(Turn),
    BlockerGone(Option<ItemSummary>, GoneBlocker),
}

/// Something that waits, before it is shown: where it ranks and the item it is on.
struct Candidate {
    heap_index: usize,
    score: f64,
    /// The caller's priority for the item's heap: the item sorts by its score times this.
    priority: HeapPriority,
    position: u32,
    /// When the item arrives, when it is a reminder to come: it has no rank, so it sorts after the ranked ones, by
    /// this, soonest first.
    to_come_until: Option<Timestamp>,
    item: Item,
    subject: CandidateSubject,
}

impl Candidate {
    /// What the candidate is ordered by among the ranked ones: its score in its own heap times the caller's priority
    /// for that heap.
    fn sort_key(&self) -> f64 {
        self.score * self.priority.as_factor()
    }

    /// Where the candidate sorts among those of one item: a gone blocker or a stuck turn first, then questions by
    /// number. A blocked item has no stuck turn, as an agent isn't sent a blocked item.
    fn order_in_item(&self) -> u32 {
        match &self.subject {
            CandidateSubject::Stuck(_) | CandidateSubject::BlockerGone(..) => 0,
            CandidateSubject::Question(question) => question.number.get(),
        }
    }
}

impl Services {
    /// The active heaps of the caller's teams where their role may view the heap, with the team and role, in the
    /// store's heap order (by name, then ID): the tie-break between heaps of the lists that merge several.
    pub(crate) async fn list_viewable_heaps(&self, principal: Principal) -> Result<Vec<ViewableHeap>, ServiceError> {
        let teams = store::teams::list_teams_for_user(&self.db, principal.user_id).await?;
        let team_ids: Vec<_> = teams.iter().map(|(team, _)| team.id).collect();
        let team_by_id: HashMap<_, (&Team, Role)> = teams.iter().map(|(team, role)| (team.id, (team, *role))).collect();
        Ok(store::heaps::list_heaps_for_teams(&self.db, &team_ids)
            .await?
            .into_iter()
            .filter(|heap| !heap.is_archived())
            .filter_map(|heap| {
                let (team, role) = *team_by_id.get(&heap.team_id)?;
                Permission::ViewHeap.is_granted_to(role).then(|| ViewableHeap {
                    team: team.clone(),
                    role,
                    heap,
                })
            })
            .collect())
    }

    /// The open questions on open items, the items whose agent turn is stuck, and the blocked items whose blocker is
    /// gone, in the active heaps of the caller's teams, ordered by the score of their item in its own heap times
    /// the caller's priority for that heap, highest first, then by heap (by name), the item's position in its heap, a stuck or
    /// gone-blocker row before the item's questions, and the question's number. Scores are those the heap's list
    /// ranks by right now. A reminder to come has no score: its rows come after the ranked ones, by the reminder's
    /// date, soonest first.
    ///
    /// An item whose open turn is held by someone other than the caller, or that is held with the note it was split
    /// from, has no rows, whatever it waits for; an item with no open turn, or one whose holder can't be traced, waits for every member.
    ///
    /// Ranking costs one pass over a heap's open items, so only heaps with something waiting are ranked, and at most
    /// [`MAX_HEAPS_PER_REQUEST`](crate::across_heaps::MAX_HEAPS_PER_REQUEST) of them: past that the caller's highest
    /// heap priorities are kept, ties by heap order, and the rows of the others are left out of the list and the
    /// count. Any member may ask; nobody sees a heap outside their teams.
    pub async fn list_waiting(&self, principal: Principal) -> Result<WaitingView, ServiceError> {
        self.list_waiting_capped(principal, MAX_WAITING_ROWS).await
    }

    /// [`list_waiting`](Self::list_waiting) with at most `max_rows` rows in place of [`MAX_WAITING_ROWS`], so the cap
    /// can be tested without a question for each of its rows.
    pub async fn list_waiting_capped(
        &self,
        principal: Principal,
        max_rows: usize,
    ) -> Result<WaitingView, ServiceError> {
        let viewable = self.list_viewable_heaps(principal).await?;
        let heaps: Vec<Heap> = viewable.iter().map(|viewable| viewable.heap.clone()).collect();
        let team_by_id: HashMap<_, (&Team, Role)> = viewable
            .iter()
            .map(|viewable| (viewable.heap.team_id, (&viewable.team, viewable.role)))
            .collect();
        let heap_ids: Vec<HeapId> = heaps.iter().map(|heap| heap.id).collect();
        let mut waiting = store::questions::list_open_questions_on_open_items(&self.db, &heap_ids).await?;
        let as_of = self.now();
        // A turn with a lapsed run counts it as failed, so it can be stuck before the lapse is written.
        let lapsed: HashSet<TurnId> = store::runs::list_unended_runs_in_heaps(&self.db, &heap_ids, false)
            .await?
            .into_iter()
            .filter(|run| run.is_lapsed(as_of))
            .map(|run| run.turn_id)
            .collect();
        let open_turns: Vec<(HeapId, Turn)> =
            store::turns::list_open_turns_in_heaps(&self.db, &heap_ids, false).await?;
        let mut held_elsewhere: HashSet<ItemId> = open_turns
            .iter()
            .filter(|(_, turn)| turn.is_held_by_another(principal.user_id))
            .map(|(_, turn)| turn.item_id)
            .collect();
        // The items split from a held note, with no turn of their own, are held with it.
        let held_notes: Vec<ItemId> = held_elsewhere.iter().copied().collect();
        let own_turns: HashSet<ItemId> = open_turns.iter().map(|(_, turn)| turn.item_id).collect();
        held_elsewhere.extend(
            store::items::list_items_made_from(&self.db, &held_notes, false)
                .await?
                .into_iter()
                .filter(|item| item.made_in_split && !own_turns.contains(&item.id))
                .map(|item| item.id),
        );
        waiting.retain(|(_, question)| !held_elsewhere.contains(&question.item_id));
        let mut stuck: Vec<(HeapId, Turn)> = open_turns
            .into_iter()
            .map(|(heap_id, turn)| (heap_id, turn.counting_lapse(lapsed.contains(&turn.id))))
            .filter(|(_, turn)| turn.is_stuck() && !held_elsewhere.contains(&turn.item_id))
            .collect();
        let mut gone = list_gone_blockers(&self.db, &heap_ids).await?;
        gone.retain(|(item, ..)| !held_elsewhere.contains(&item.id));
        if waiting.is_empty() && stuck.is_empty() && gone.is_empty() {
            return Ok(WaitingView {
                count: 0,
                rows: Vec::new(),
                heaps_left_out: 0,
            });
        }

        let priorities = store::heap_priorities::list_heap_priorities(&self.db, principal.user_id, &heap_ids).await?;
        let with_rows: HashSet<HeapId> = waiting
            .iter()
            .map(|(heap_id, _)| *heap_id)
            .chain(stuck.iter().map(|(heap_id, _)| *heap_id))
            .chain(gone.iter().map(|(item, ..)| item.heap_id))
            .collect();
        let ranked_candidates: Vec<_> = heaps
            .iter()
            .enumerate()
            .filter(|(_, heap)| with_rows.contains(&heap.id))
            .map(|(heap_index, heap)| {
                (
                    heap_index,
                    priorities.get(&heap.id).copied().unwrap_or(HeapPriority::DEFAULT),
                )
            })
            .collect();
        let (kept, heaps_left_out) = heaps_to_rank(&ranked_candidates, self.max_heaps_per_request);
        let mut candidates = Vec::with_capacity(waiting.len());
        for (heap_index, heap) in heaps.iter().enumerate() {
            if !kept.contains(&heap_index) {
                continue;
            }
            let priority = priorities.get(&heap.id).copied().unwrap_or(HeapPriority::DEFAULT);
            let (mine, rest): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|(id, _)| *id == heap.id);
            waiting = rest;
            let (mine_stuck, rest): (Vec<_>, Vec<_>) = stuck.into_iter().partition(|(id, _)| *id == heap.id);
            stuck = rest;
            let (mine_gone, rest): (Vec<_>, Vec<_>) = gone.into_iter().partition(|(item, ..)| item.heap_id == heap.id);
            gone = rest;
            if mine.is_empty() && mine_stuck.is_empty() && mine_gone.is_empty() {
                continue;
            }
            let OpenRanking {
                items,
                ranking,
                to_come,
                ..
            } = rank_open_items(&self.db, heap, as_of, as_of).await?;
            let ranks: HashMap<ItemId, (f64, u32)> = ranking
                .iter()
                .map(|ranked| (ranked.item_id, (ranked.score, ranked.position)))
                .collect();
            let by_id: HashMap<ItemId, &Item> = items.iter().map(|item| (item.id, item)).collect();
            let to_come_by_id: HashMap<ItemId, &Item> = to_come.iter().map(|item| (item.id, item)).collect();
            for (_, question) in mine {
                // A reminder to come has no rank, but its question waits all the same: it comes after the ranked ones.
                if let Some(item) = to_come_by_id.get(&question.item_id) {
                    candidates.push(Candidate {
                        heap_index,
                        score: 0.0,
                        priority,
                        position: 0,
                        to_come_until: item.arrives_at,
                        item: (*item).clone(),
                        subject: CandidateSubject::Question(question),
                    });
                    continue;
                }
                // An item closed since the questions were read is gone from the ranking, and doesn't wait.
                let (Some(item), Some(&(score, position))) =
                    (by_id.get(&question.item_id), ranks.get(&question.item_id))
                else {
                    continue;
                };
                candidates.push(Candidate {
                    heap_index,
                    score,
                    priority,
                    position,
                    to_come_until: None,
                    item: (*item).clone(),
                    subject: CandidateSubject::Question(question),
                });
            }
            for (_, turn) in mine_stuck {
                let (Some(item), Some(&(score, position))) = (by_id.get(&turn.item_id), ranks.get(&turn.item_id))
                else {
                    continue;
                };
                candidates.push(Candidate {
                    heap_index,
                    score,
                    priority,
                    position,
                    to_come_until: None,
                    item: (*item).clone(),
                    subject: CandidateSubject::Stuck(turn),
                });
            }
            for (blocked, blocker, how) in mine_gone {
                // An item changed since it was read is taken as the ranking read it, which is later: it waits only if
                // it is still blocked by the same gone blocker.
                let still_gone = |item: &Item| item.blocked_by() == blocked.blocked_by();
                // A reminder to come has no rank, but it waits all the same, after the ranked rows like its questions.
                if let Some(item) = to_come_by_id.get(&blocked.id) {
                    if still_gone(item) {
                        candidates.push(Candidate {
                            heap_index,
                            score: 0.0,
                            priority,
                            position: 0,
                            to_come_until: item.arrives_at,
                            item: (*item).clone(),
                            subject: CandidateSubject::BlockerGone(blocker, how),
                        });
                    }
                    continue;
                }
                let (Some(item), Some(&(score, position))) = (by_id.get(&blocked.id), ranks.get(&blocked.id)) else {
                    continue;
                };
                if !still_gone(item) {
                    continue;
                }
                candidates.push(Candidate {
                    heap_index,
                    score,
                    priority,
                    position,
                    to_come_until: None,
                    item: (*item).clone(),
                    subject: CandidateSubject::BlockerGone(blocker, how),
                });
            }
        }

        candidates.sort_by(|a, b| {
            a.to_come_until
                .is_some()
                .cmp(&b.to_come_until.is_some())
                .then_with(|| b.sort_key().total_cmp(&a.sort_key()))
                .then_with(|| a.to_come_until.cmp(&b.to_come_until))
                .then_with(|| a.heap_index.cmp(&b.heap_index))
                .then_with(|| a.position.cmp(&b.position))
                // Reminders to come share a date and a position; keep each one's rows together, in the list's order.
                .then_with(|| a.item.created_at.cmp(&b.item.created_at))
                .then_with(|| a.item.id.cmp(&b.item.id))
                .then_with(|| a.order_in_item().cmp(&b.order_in_item()))
        });
        let count = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
        candidates.truncate(max_rows);

        let user_ids: Vec<UserId> = candidates
            .iter()
            .filter_map(|candidate| match &candidate.subject {
                CandidateSubject::Question(question) => question.asked_by,
                CandidateSubject::Stuck(_) | CandidateSubject::BlockerGone(..) => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let users: HashMap<UserId, User> = store::users::list_users(&self.db, &user_ids)
            .await?
            .into_iter()
            .map(|user| (user.id, user))
            .collect();
        let step_item_ids: Vec<ItemId> = candidates
            .iter()
            .filter(|candidate| matches!(&candidate.subject, CandidateSubject::Question(q) if q.step.is_some()))
            .map(|candidate| candidate.item.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let step_titles: HashMap<(ItemId, StepNumber), Title> = if step_item_ids.is_empty() {
            HashMap::new()
        } else {
            store::steps::list_step_titles(&self.db, &step_item_ids).await?
        };

        let item_ids: Vec<ItemId> = candidates
            .iter()
            .map(|candidate| candidate.item.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let open_turns = turn_views(
            &self.db,
            store::turns::list_open_turns(&self.db, &item_ids).await?.into_values(),
            as_of,
            false,
        )
        .await?;

        let rows = candidates
            .into_iter()
            .filter_map(|candidate| {
                let heap = &heaps[candidate.heap_index];
                let (team, role) = *team_by_id.get(&heap.team_id)?;
                let turn = open_turns.get(&candidate.item.id).cloned();
                let turn_is_stuck = turn.as_ref().is_some_and(TurnView::is_stuck);
                let (subject, step_title, open_questions, blocker_gone) = match candidate.subject {
                    CandidateSubject::Question(question) => {
                        let step_title = question
                            .step
                            .and_then(|step| step_titles.get(&(candidate.item.id, step)).cloned());
                        let view = QuestionView {
                            // Waiting for me already leaves out every item held by someone else (`held_elsewhere`).
                            allowed_actions: allowed_question_actions(
                                &candidate.item,
                                heap,
                                role,
                                question.state(),
                                false,
                            ),
                            asked_by: question.asked_by.and_then(|id| users.get(&id).cloned()),
                            replied_by: None,
                            changed_since_last_run: false,
                            // An open question isn't withdrawn.
                            withdrawn_by: None,
                            question,
                        };
                        (WaitingSubject::Question(Box::new(view)), step_title, 1, false)
                    }
                    CandidateSubject::Stuck(stuck_turn) => {
                        let allowed_actions = allowed_item_actions(
                            &candidate.item,
                            heap,
                            role,
                            Some(OpenTurn {
                                stuck: true,
                                held_by_another: false,
                            }),
                            as_of,
                        )
                        .into_iter()
                        .filter(|action| matches!(action, ItemAction::Retry | ItemAction::TakeBack))
                        .collect();
                        let view = StuckView {
                            failed_runs: stuck_turn.failed_runs,
                            reason: turn.as_ref().and_then(|turn| turn.stuck_reason.clone()),
                            goal: stuck_turn.goal,
                            allowed_actions,
                        };
                        (WaitingSubject::Stuck(view), None, 0, false)
                    }
                    CandidateSubject::BlockerGone(blocker, gone) => {
                        // Unblock is a change of state; Open needs nothing but the item.
                        let allowed_actions = allowed_item_actions(
                            &candidate.item,
                            heap,
                            role,
                            turn.as_ref().map(|_| OpenTurn {
                                stuck: turn_is_stuck,
                                held_by_another: false,
                            }),
                            as_of,
                        )
                        .into_iter()
                        .filter(|action| matches!(action, ItemAction::ChangeState))
                        .collect();
                        let view = BlockerGoneView {
                            blocker,
                            gone,
                            allowed_actions,
                        };
                        (WaitingSubject::BlockerGone(Box::new(view)), None, 0, true)
                    }
                };
                Some(WaitingRow {
                    // The row's item waits for the person: it has an open question, a stuck turn or a gone blocker.
                    with_agent: with_agent(
                        &candidate.item,
                        heap,
                        open_questions,
                        turn.is_some(),
                        turn_is_stuck,
                        blocker_gone,
                    ),
                    turn,
                    heap: heap.clone(),
                    team: team.clone(),
                    priority: candidate.priority,
                    step_title,
                    subject,
                    item: candidate.item,
                })
            })
            .collect();

        tracing::debug!(user_id = %principal.user_id, count, "listed waiting");
        Ok(WaitingView {
            count,
            rows,
            heaps_left_out,
        })
    }
}

/// The blocked items of `heap_ids` whose blocker is gone ([`Item::blocker_gone`]), each with its blocker, none when it
/// is in another team ([`GoneBlocker::other_team`]), and how it went, oldest first. Shared by Waiting for me and the
/// agents' queue, which counts what waits.
pub(crate) async fn list_gone_blockers(
    db: &impl store::ConnectionTrait,
    heap_ids: &[HeapId],
) -> Result<Vec<(Item, Option<ItemSummary>, GoneBlocker)>, ServiceError> {
    let blocked = store::items::list_blocked_items_with_blocker(db, heap_ids).await?;
    if blocked.is_empty() {
        return Ok(Vec::new());
    }
    let blockers: HashMap<ItemId, ItemSummary> =
        store::items::list_blockers(db, blocked.iter().filter_map(Item::blocked_by).collect::<BTreeSet<_>>())
            .await?
            .into_iter()
            .map(|blocker| (blocker.id, blocker))
            .collect();
    let mut gone = gone_blockers(db, &blocked, &blockers).await?;
    Ok(blocked
        .into_iter()
        .filter_map(|item| {
            let how = gone.remove(&item.id)?;
            let blocker = blockers.get(&item.blocked_by()?)?.clone();
            Some((item, (!how.other_team).then_some(blocker), how))
        })
        .collect())
}
