//! A person's agent heaps: the heaps their agent takes work from. Reading, adding to and taking from the set.

use std::collections::{HashMap, HashSet};

use domain::agent::{Agent, MAX_AGENTS};
use domain::audit::{AuditAction, AuditField, EntityType};
use domain::heap::Heap;
use domain::item::{Item, ItemSummary};
use domain::oauth::DeviceName;
use domain::permission::Permission;
use domain::team::Team;
use domain::turn::{TakeBackWhy, Turn};
use domain::{AgentId, HeapId, ItemId, TeamId, Timestamp, TurnId, UserId};
use serde_json::json;
use store::audit::NewAuditEntry;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::authorize_heap;
use crate::{Principal, ServiceError, Services};

/// A heap in the set, with its team and how many open turns the caller opened in it.
#[derive(Debug)]
pub struct AgentHeap {
    pub heap: Heap,
    pub team: Team,
    pub held: u32,
}

/// One of the caller's agents, with its own heaps and its last limited run.
#[derive(Debug)]
pub struct AgentView {
    pub agent: Agent,
    pub heaps: Vec<AgentHeap>,
    pub last_limit: Option<AgentLimitView>,
}

/// A run of an agent that ended at the agent tool's usage limit.
#[derive(Debug)]
pub struct AgentLimitView {
    pub at: Timestamp,
    pub resets_at: Option<Timestamp>,
    pub window: Option<String>,
    /// The run's item and the heap and team it is in, or `None` when the caller may no longer view that heap.
    pub item: Option<(ItemSummary, Heap, Team)>,
}

/// The set after a write, and whether the write changed it.
#[derive(Debug)]
pub struct AgentHeapChange {
    pub changed: bool,
    pub heaps: Vec<AgentHeap>,
    /// Items whose turns are taken back by taking the heap out (or would be, when `changed` is false).
    pub taken_back: Vec<HeldItem>,
    /// Items whose turns have a live run: they stay open until it ends, then are taken back.
    pub finishing: Vec<HeldItem>,
}

/// An item the agent holds, with where it is.
#[derive(Debug)]
pub struct HeldItem {
    pub item: Item,
    pub heap: Heap,
    pub team: Team,
}

/// The open turns of one person in the heaps leaving their set, with what is needed to name them.
#[derive(Default)]
struct Held {
    taken_back: Vec<Turn>,
    finishing: Vec<Turn>,
    heap_of: HashMap<TurnId, HeapId>,
    heaps: HashMap<HeapId, Heap>,
    items: HashMap<ItemId, Item>,
    teams: HashMap<TeamId, Team>,
}

impl Held {
    fn list(&self, turns: &[Turn]) -> Vec<HeldItem> {
        turns
            .iter()
            .filter_map(|turn| {
                let heap = self.heaps.get(self.heap_of.get(&turn.id)?)?;
                Some(HeldItem {
                    item: self.items.get(&turn.item_id)?.clone(),
                    heap: heap.clone(),
                    team: self.teams.get(&heap.team_id)?.clone(),
                })
            })
            .collect()
    }
}

/// The heaps `user_id`'s agent takes work from, when `stored` is the set it keeps: the one rule the queue,
/// sends, taking a heap out and the end of a run all share, applied to a working set or to the reach.
///
/// A stored heap counts when it is active and `user_id` may edit items in it; the others are skipped, and nothing is
/// walked below them. Down from those that count, every heap made from an item in one of them counts, unless it is
/// archived (see [`with_made_heaps`]). A made heap needs no check of its own: it is in its note's team, and access is
/// by team role.
pub(crate) async fn effective_agent_heaps(
    db: &impl ConnectionTrait,
    user_id: UserId,
    stored: &[HeapId],
) -> Result<Vec<Heap>, ServiceError> {
    let person = Principal {
        user_id,
        run: None,
        review: None,
        source: None,
    };
    let mut counted = Vec::new();
    for &heap_id in stored {
        match authorize_heap(db, person, heap_id, Permission::EditItems).await {
            Ok(access) if !access.heap.is_archived() => counted.push(access.heap),
            Ok(_) | Err(ServiceError::NotFound | ServiceError::Forbidden(_)) => {}
            Err(error) => return Err(error),
        }
    }
    with_made_heaps(db, counted).await
}

/// `start` and, down from it, every heap made from an item in one of them, each once. An archived made heap is
/// skipped: it has no open turn to give and would fail a claim, so it isn't walked below either.
pub(crate) async fn with_made_heaps(db: &impl ConnectionTrait, start: Vec<Heap>) -> Result<Vec<Heap>, ServiceError> {
    let mut seen: HashSet<HeapId> = HashSet::new();
    let mut heaps: Vec<Heap> = start.into_iter().filter(|heap| seen.insert(heap.id)).collect();
    let mut frontier: Vec<HeapId> = heaps.iter().map(|heap| heap.id).collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for made in store::heaps::list_heaps_made_from_items_in(db, &frontier).await? {
            if !made.is_archived() && seen.insert(made.id) {
                next.push(made.id);
                heaps.push(made);
            }
        }
        frontier = next;
    }
    Ok(heaps)
}

/// The heaps in `made` and, down from them, every heap made from an item in one of them, archived ones skipped as
/// [`with_made_heaps`] skips them, in heap ID order: the heaps that can leave a person's agent heaps when what
/// `made` hangs from (an item that moves, a heap that is archived) does.
pub(crate) async fn heaps_below(db: &impl ConnectionTrait, made: Vec<Heap>) -> Result<Vec<HeapId>, ServiceError> {
    let made: Vec<Heap> = made.into_iter().filter(|heap| !heap.is_archived()).collect();
    let mut below: Vec<HeapId> = with_made_heaps(db, made)
        .await?
        .into_iter()
        .map(|heap| heap.id)
        .collect();
    below.sort();
    Ok(below)
}

/// The open turns of some heaps, read under their locks, with the heaps.
#[derive(Default)]
struct OpenTurns {
    heaps: HashMap<HeapId, Heap>,
    /// Turns with a live run, which stay open until it ends, with their heap.
    finishing: Vec<(HeapId, Turn)>,
    /// The other open turns, with their heap.
    rest: Vec<(HeapId, Turn)>,
}

/// Locks `heaps` in the order given (heap ID order) and reads their open turns, as locking reads, in heap then turn
/// order, split into those with a live run at `now` and the rest. A heap already locked by the transaction is locked
/// again, which changes nothing.
async fn read_open_turns(
    txn: &impl ConnectionTrait,
    heaps: &[HeapId],
    now: Timestamp,
) -> Result<OpenTurns, ServiceError> {
    let mut open = OpenTurns::default();
    for &id in heaps {
        if let Some(heap) = store::heaps::lock_heap(txn, id).await? {
            open.heaps.insert(id, heap);
        }
    }
    let live: HashSet<TurnId> = store::runs::list_unended_runs_in_heaps(txn, heaps, true)
        .await?
        .into_iter()
        .filter(|run| run.is_live(now))
        .map(|run| run.turn_id)
        .collect();
    let mut turns = store::turns::list_open_turns_in_heaps(txn, heaps, true).await?;
    turns.sort_by_key(|(heap_id, turn)| (*heap_id, turn.id));
    for (heap_id, turn) in turns {
        if live.contains(&turn.id) {
            open.finishing.push((heap_id, turn));
        } else {
            open.rest.push((heap_id, turn));
        }
    }
    Ok(open)
}

/// The heaps `user_id`'s agents take work from, all of them together: the default set and every agent's own heaps,
/// through [`effective_agent_heaps`]. What the invariant and sends check, not one agent's queue (see
/// [`working_set`]). With `lock`, both stored sets are read with locking reads.
pub(crate) async fn person_reach(
    db: &impl ConnectionTrait,
    user_id: UserId,
    lock: bool,
) -> Result<Vec<Heap>, ServiceError> {
    let default = if lock {
        store::agent_heaps::list_agent_heaps_locking(db, user_id).await?
    } else {
        store::agent_heaps::list_agent_heaps(db, user_id).await?
    };
    let own = store::agents::list_all_own_heaps(db, user_id, lock).await?;
    let stored: Vec<HeapId> = default
        .into_iter()
        .chain(own)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    effective_agent_heaps(db, user_id, &stored).await
}

/// The heaps one agent of `user_id` takes work from: the agent's own heaps if it has any, else the default set, through
/// [`effective_agent_heaps`]. No agent, or a name that is none of theirs, has the default set.
pub(crate) async fn working_set(
    db: &impl ConnectionTrait,
    user_id: UserId,
    agent: Option<&str>,
) -> Result<Vec<Heap>, ServiceError> {
    let mut stored = Vec::new();
    if let Some(name) = agent
        && let Some(agent_id) = store::agents::find_agent_by_name(db, user_id, name).await?
    {
        stored = store::agents::list_own_heaps(db, agent_id).await?;
    }
    if stored.is_empty() {
        stored = store::agent_heaps::list_agent_heaps(db, user_id).await?;
    }
    effective_agent_heaps(db, user_id, &stored).await
}

/// Whether the agents of `user_id` take work from `heap_id`: it is in their [`person_reach`]. Reads the sets with
/// locking reads, so every caller holds a heap's lock in a transaction.
pub(crate) async fn takes_work_from(
    db: &impl ConnectionTrait,
    user_id: UserId,
    heap_id: HeapId,
) -> Result<bool, ServiceError> {
    let heaps = person_reach(db, user_id, true).await?;
    Ok(heaps.iter().any(|heap| heap.id == heap_id))
}

/// [`takes_work_from`] for a turn's holder, which is nobody for a turn with none.
pub(crate) async fn holder_takes_work_from(
    db: &impl ConnectionTrait,
    holder: Option<UserId>,
    heap_id: HeapId,
) -> Result<bool, ServiceError> {
    match holder {
        Some(holder) => takes_work_from(db, holder, heap_id).await,
        None => Ok(false),
    }
}

impl Services {
    /// The id of `user_id`'s agent named `name`, made or brought back when it isn't live. Fails with
    /// [`ServiceError::TooManyAgents`] when that would make a live agent beyond [`MAX_AGENTS`]. Naming a live agent
    /// always works. The count takes no lock, so two requests that race to name new agents at 49 may both pass: the
    /// cap is a soft bound, as [`domain::heap::MAX_TEAM_HEAPS`] is.
    pub(crate) async fn find_or_insert_agent_within_cap(
        &self,
        db: &impl ConnectionTrait,
        user_id: UserId,
        name: &DeviceName,
        now: Timestamp,
    ) -> Result<AgentId, ServiceError> {
        if !store::agents::has_live_agent(db, user_id, name).await?
            && store::agents::count_live_agents(db, user_id).await? >= MAX_AGENTS
        {
            return Err(ServiceError::TooManyAgents { max: MAX_AGENTS });
        }
        Ok(store::agents::find_or_insert_agent(db, user_id, name, AgentId::from_uuid(self.new_id(now)), now).await?)
    }

    /// The caller's agents that are not removed, ordered by name then ID, each with its own heaps (see
    /// [`Services::list_agent_heaps`] for which and in what order), and the run of each that last ended as limited.
    /// That run's item and heap are left out when the caller may not view the heap now.
    pub async fn list_agents(&self, principal: Principal) -> Result<Vec<AgentView>, ServiceError> {
        let list = store::agents::list_agents(&self.db, principal.user_id).await?;
        let ids: Vec<AgentId> = list.iter().map(|agent| agent.id).collect();
        let limited = store::runs::last_limited_runs(&self.db, &ids).await?;
        let item_ids: Vec<ItemId> = limited.values().map(|(run, _)| run.item_id).collect();
        let items: HashMap<ItemId, Item> = store::items::list_items_by_ids(&self.db, &item_ids)
            .await?
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let heap_ids: Vec<HeapId> = items.values().map(|item| item.heap_id).collect();
        let item_heaps: HashMap<HeapId, Heap> = store::heaps::find_heaps(&self.db, &heap_ids)
            .await?
            .into_iter()
            .map(|heap| (heap.id, heap))
            .collect();
        let teams: HashMap<TeamId, Team> = store::teams::list_teams_for_user(&self.db, principal.user_id)
            .await?
            .into_iter()
            .filter(|(_, role)| Permission::ViewHeap.is_granted_to(*role))
            .map(|(team, _)| (team.id, team))
            .collect();
        let mut agents = Vec::new();
        for agent in list {
            let heaps = self.load_agent_heaps(&self.db, principal, Some(agent.id)).await?;
            let last_limit = limited.get(&agent.id).map(|(run, ended)| {
                let item = items.get(&run.item_id).and_then(|item| {
                    let heap = item_heaps.get(&item.heap_id)?;
                    let team = teams.get(&heap.team_id)?;
                    Some((ItemSummary::from(item), heap.clone(), team.clone()))
                });
                AgentLimitView {
                    at: ended.at,
                    resets_at: ended.limit_resets_at,
                    window: ended.limit_window.clone(),
                    item,
                }
            });
            agents.push(AgentView {
                agent,
                heaps,
                last_limit,
            });
        }
        Ok(agents)
    }

    /// The heaps in the caller's default set that are of teams they are a member of now, archived ones included,
    /// ordered by team slug then heap slug.
    pub async fn list_agent_heaps(&self, principal: Principal) -> Result<Vec<AgentHeap>, ServiceError> {
        self.load_agent_heaps(&self.db, principal, None).await
    }

    /// Adds the heap to the caller's default set, or to the own set of their agent named `agent`, which the write
    /// makes if it is new and brings back if it was removed. Like the default heap, any role that may view the heap
    /// may do it, on an active or an archived heap, and non-members get [`ServiceError::NotFound`]. A heap already in
    /// the set succeeds and writes nothing. Answers with the set written.
    pub async fn add_agent_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
        agent: Option<&DeviceName>,
    ) -> Result<AgentHeapChange, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, as for the default heap: two requests of one person write one row and one entry.
        store::teams::lock_team(&txn, personal_team).await?;
        authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
        let now = self.now();
        let (changed, agent_id) = match agent {
            None => (
                store::agent_heaps::add_agent_heap(&txn, principal.user_id, heap_id, now).await?,
                None,
            ),
            Some(name) => {
                let id = self
                    .find_or_insert_agent_within_cap(&txn, principal.user_id, name, now)
                    .await?;
                (store::agents::add_own_heap(&txn, id, heap_id, now).await?, Some(id))
            }
        };
        if changed {
            let entry = self.agent_heap_entry(
                principal,
                personal_team,
                principal.user_id,
                AuditAction::AgentHeapAdded,
                heap_id,
                agent.map(DeviceName::as_str),
                now,
            );
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        let heaps = self.load_agent_heaps(&txn, principal, agent_id).await?;
        txn.commit().await.map_err(StoreError::from)?;
        if changed {
            tracing::info!(user_id = %principal.user_id, %heap_id, "agent heap added");
        }
        Ok(AgentHeapChange {
            changed,
            heaps,
            taken_back: Vec::new(),
            finishing: Vec::new(),
        })
    }

    /// Takes the heap out of the caller's default set, or out of the own set of their agent named `agent` (a name
    /// that is none of theirs is [`ServiceError::NotFound`]). A heap that isn't in the set succeeds and writes nothing.
    /// Access as for [`Services::add_agent_heap`].
    ///
    /// The turns the caller opened in the heap, and in the heaps made from its items that the rest of the reach
    /// ([`effective_agent_heaps`]: the default set and every agent's own heaps, less this one row) doesn't reach, are
    /// read under those heaps' locks. Those with a live run `finishing`: they stay open and are
    /// taken back when their last run ends without ending the turn. The rest are `taken_back`. Without `take_back`,
    /// when either list isn't empty, nothing changes and the answer has `changed: false` and the lists: a preview.
    /// With it, the heap is taken out and the `taken_back` turns are taken back, with their runs' questions
    /// withdrawn. Answers with the set written.
    pub async fn remove_agent_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
        agent: Option<&DeviceName>,
        take_back: bool,
    ) -> Result<AgentHeapChange, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, as for the default heap: two requests of one person write one row and one entry.
        store::teams::lock_team(&txn, personal_team).await?;
        let access = authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
        let agent_id = match agent {
            None => None,
            // An agent that was removed is not found: only a write brings it back.
            Some(name) => Some(
                store::agents::list_agents(&txn, principal.user_id)
                    .await?
                    .into_iter()
                    .find(|agent| agent.name.as_str() == name.as_str())
                    .ok_or(ServiceError::NotFound)?
                    .id,
            ),
        };
        let default = store::agent_heaps::list_agent_heaps(&txn, principal.user_id).await?;
        let mut rest = default.clone();
        rest.extend(store::agents::list_all_own_heaps(&txn, principal.user_id, false).await?);
        let in_set = match agent_id {
            None => default.contains(&heap_id),
            Some(id) => store::agents::list_own_heaps(&txn, id).await?.contains(&heap_id),
        };
        let mut held = Held::default();
        if in_set {
            remove_one(&mut rest, heap_id);
            held = self
                .read_leaving(&txn, principal.user_id, vec![access.heap], &rest)
                .await?;
        }
        let holds = !held.taken_back.is_empty() || !held.finishing.is_empty();
        if !take_back && holds {
            let heaps = self.load_agent_heaps(&txn, principal, agent_id).await?;
            return Ok(AgentHeapChange {
                changed: false,
                heaps,
                taken_back: held.list(&held.taken_back),
                finishing: held.list(&held.finishing),
            });
        }
        let now = self.now();
        let changed = match agent_id {
            None => store::agent_heaps::remove_agent_heap(&txn, principal.user_id, heap_id, now).await?,
            Some(id) => store::agents::remove_own_heap(&txn, id, heap_id, now).await?,
        };
        if changed {
            let entry = self.agent_heap_entry(
                principal,
                personal_team,
                principal.user_id,
                AuditAction::AgentHeapRemoved,
                heap_id,
                agent.map(DeviceName::as_str),
                now,
            );
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        self.take_back_held(&txn, principal, &held, now).await?;
        let heaps = self.load_agent_heaps(&txn, principal, agent_id).await?;
        let (taken_back, finishing) = (held.list(&held.taken_back), held.list(&held.finishing));
        txn.commit().await.map_err(StoreError::from)?;
        if changed {
            tracing::info!(
                user_id = %principal.user_id,
                %heap_id,
                taken_back = taken_back.len(),
                finishing = finishing.len(),
                "agent heap taken out"
            );
        }
        Ok(AgentHeapChange {
            changed,
            heaps,
            taken_back,
            finishing,
        })
    }

    /// Removes the caller's agent named `name`: its own heaps are taken out, and the agent is marked removed (its
    /// runs refer to it). A name that is none of theirs, or of an agent already removed, is
    /// [`ServiceError::NotFound`]. The preview and `take_back` are as for [`Services::remove_agent_heap`], over all
    /// its own heaps together: what the default set and the other agents' own heaps don't reach. The answer has no
    /// heaps.
    pub async fn remove_agent(
        &self,
        principal: Principal,
        name: &str,
        take_back: bool,
    ) -> Result<AgentHeapChange, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        store::teams::lock_team(&txn, personal_team).await?;
        let agent = store::agents::list_agents(&txn, principal.user_id)
            .await?
            .into_iter()
            .find(|agent| agent.name.as_str() == name)
            .ok_or(ServiceError::NotFound)?;
        let own = store::agents::list_own_heaps(&txn, agent.id).await?;
        let mut rest = store::agent_heaps::list_agent_heaps(&txn, principal.user_id).await?;
        rest.extend(store::agents::list_all_own_heaps(&txn, principal.user_id, false).await?);
        for &heap_id in &own {
            remove_one(&mut rest, heap_id);
        }
        let starts = store::heaps::find_heaps(&txn, &own).await?;
        let held = self.read_leaving(&txn, principal.user_id, starts, &rest).await?;
        let holds = !held.taken_back.is_empty() || !held.finishing.is_empty();
        if !take_back && holds {
            return Ok(AgentHeapChange {
                changed: false,
                heaps: Vec::new(),
                taken_back: held.list(&held.taken_back),
                finishing: held.list(&held.finishing),
            });
        }
        let now = self.now();
        // A run making a heap from its item adds an own row without the personal team's lock, and the heap locks
        // don't order the two (the run may hold a heap this one doesn't). The agent row does: the run's
        // `join_agent_heaps` takes it too, after its heap locks. Take it, then read the rows again, and take out every
        // one that is there now; a run after this sees the agent removed and joins the default set.
        if store::agents::lock_agent(&txn, agent.id).await? {
            return Err(ServiceError::NotFound);
        }
        for heap_id in store::agents::list_own_heaps_locking(&txn, agent.id).await? {
            if store::agents::remove_own_heap(&txn, agent.id, heap_id, now).await? {
                let entry = self.agent_heap_entry(
                    principal,
                    personal_team,
                    principal.user_id,
                    AuditAction::AgentHeapRemoved,
                    heap_id,
                    Some(name),
                    now,
                );
                store::audit::insert_audit_entry(&txn, &entry).await?;
            }
        }
        store::agents::remove_agent(&txn, agent.id, now).await?;
        let entry = self.team_audit_entry(
            principal,
            personal_team,
            AuditAction::AgentRemoved,
            EntityType::User,
            *principal.user_id.as_uuid(),
            json!({ AuditField::Agent.code(): name }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        self.take_back_held(&txn, principal, &held, now).await?;
        let (taken_back, finishing) = (held.list(&held.taken_back), held.list(&held.finishing));
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(
            user_id = %principal.user_id,
            taken_back = taken_back.len(),
            finishing = finishing.len(),
            "agent removed"
        );
        Ok(AgentHeapChange {
            changed: true,
            heaps: Vec::new(),
            taken_back,
            finishing,
        })
    }

    /// The open turns `user_id` opened in `starts` and the heaps made below them that `rest` (stored heaps, through
    /// [`effective_agent_heaps`]) doesn't reach, read under those heaps' locks. Walked from `starts` themselves, not
    /// from the set before: a heap that no longer counts (archived, or one the caller may no longer edit) still gives
    /// back the turns the caller holds in it.
    async fn read_leaving(
        &self,
        txn: &impl ConnectionTrait,
        user_id: UserId,
        starts: Vec<Heap>,
        rest: &[HeapId],
    ) -> Result<Held, ServiceError> {
        let after: HashSet<HeapId> = effective_agent_heaps(txn, user_id, rest)
            .await?
            .into_iter()
            .map(|heap| heap.id)
            .collect();
        let mut leaving: Vec<HeapId> = with_made_heaps(txn, starts)
            .await?
            .into_iter()
            .map(|heap| heap.id)
            .filter(|id| !after.contains(id))
            .collect();
        leaving.sort();
        self.read_held(txn, user_id, &leaving).await
    }

    /// Takes back the `taken_back` turns of `held` as the caller.
    async fn take_back_held(
        &self,
        txn: &impl ConnectionTrait,
        principal: Principal,
        held: &Held,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let person = Principal { run: None, ..principal };
        for turn in &held.taken_back {
            let heap = &held.heaps[&held.heap_of[&turn.id]];
            self.take_back_turn(txn, heap, person, turn, TakeBackWhy::AgentHeapRemoved, now)
                .await?;
        }
        Ok(())
    }

    /// Locks `heaps` in the order given (heap ID order) and reads the open turns `user_id` opened in them, as locking
    /// reads, split into those with a live run and the rest.
    async fn read_held(
        &self,
        txn: &impl ConnectionTrait,
        user_id: UserId,
        heaps: &[HeapId],
    ) -> Result<Held, ServiceError> {
        let open = read_open_turns(txn, heaps, self.now()).await?;
        let mut held = Held {
            heaps: open.heaps,
            ..Held::default()
        };
        let theirs = |(_, turn): &(HeapId, Turn)| turn.opened_by == Some(user_id);
        for (heap_id, turn) in open.finishing.into_iter().filter(theirs) {
            held.heap_of.insert(turn.id, heap_id);
            held.finishing.push(turn);
        }
        for (heap_id, turn) in open.rest.into_iter().filter(theirs) {
            held.heap_of.insert(turn.id, heap_id);
            held.taken_back.push(turn);
        }
        let ids: Vec<ItemId> = held
            .taken_back
            .iter()
            .chain(&held.finishing)
            .map(|turn| turn.item_id)
            .collect();
        for item in store::items::list_items_by_ids(txn, &ids).await? {
            held.items.insert(item.id, item);
        }
        let team_ids: Vec<TeamId> = held.heaps.values().map(|heap| heap.team_id).collect();
        for team_id in team_ids {
            if let Some(team) = store::teams::find_team(txn, team_id).await? {
                held.teams.insert(team_id, team);
            }
        }
        Ok(held)
    }

    /// Locks `heaps` in the order given (heap ID order) and takes back their open turns whose person's agent no longer
    /// takes work from the turn's heap, one `AgentHeapRemoved` entry each in that heap, as taking the heap out of the
    /// agent heaps does. Returns how many it took back. A turn with a live run stays, and is taken back when the run
    /// ends ([`Services::release_if_outside_agent_heaps`]); one whose opener can't be traced is left as it was, since
    /// the caller's change changes nothing for it.
    ///
    /// For a write that can take heaps out of agent heaps for everyone (a move, an archive), after that write, with
    /// `heaps` read before it where the write hides them from the walk.
    pub(crate) async fn take_back_turns_outside_agent_heaps(
        &self,
        txn: &impl ConnectionTrait,
        principal: Principal,
        heaps: &[HeapId],
        now: Timestamp,
    ) -> Result<usize, ServiceError> {
        if heaps.is_empty() {
            return Ok(0);
        }
        let open = read_open_turns(txn, heaps, now).await?;
        let mut taken_back = 0;
        for (heap_id, turn) in &open.rest {
            if turn.opened_by.is_none() || holder_takes_work_from(txn, turn.opened_by, *heap_id).await? {
                continue;
            }
            if self
                .take_back_turn(
                    txn,
                    &open.heaps[heap_id],
                    principal,
                    turn,
                    TakeBackWhy::AgentHeapRemoved,
                    now,
                )
                .await?
            {
                taken_back += 1;
            }
        }
        Ok(taken_back)
    }

    /// Adds the heap to `principal`'s set when it isn't one the agent takes work from (see
    /// [`takes_work_from`]), if `accept_heap` says so, and refuses with [`ServiceError::HeapNotAgents`] otherwise.
    /// The caller holds the heap's lock, which serializes two sends that add it; it doesn't take the personal team's
    /// lock (the leave path takes it before the heap's, so taking the heap's first here would invert the order).
    pub(crate) async fn require_agent_heap(
        &self,
        txn: &impl ConnectionTrait,
        principal: Principal,
        heap_id: HeapId,
        accept_heap: bool,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        if takes_work_from(txn, principal.user_id, heap_id).await? {
            return Ok(());
        }
        if !accept_heap {
            return Err(ServiceError::HeapNotAgents { heap_id });
        }
        self.join_agent_heaps(txn, principal, heap_id, None, now).await
    }

    /// Puts the heap in `principal`'s set, with `agent_heap_added` in their personal team when the row is new: in the
    /// own set of the agent `agent_id` if it has any own heaps, else in the default set. Like
    /// [`Self::require_agent_heap`], it doesn't take the personal team's lock: the caller holds the heap's lock, or
    /// made the heap in the same transaction.
    pub(crate) async fn join_agent_heaps(
        &self,
        txn: &impl ConnectionTrait,
        principal: Principal,
        heap_id: HeapId,
        agent_id: Option<AgentId>,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let user = store::users::find_user(txn, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(txn, &user).await?;
        // The agent's own set when it has one, else the default set (also when it was removed). The agent row orders
        // this against `remove_agent`, which takes the row after its heap locks and before reading the own rows (the
        // heap locks alone don't: the two may hold different heaps), and orders two runs of the agent against each
        // other, which would otherwise deadlock on MySQL's range locks. Then a locking read: the transaction's
        // snapshot may not show a removal of its last own heap, or a first add, committed since.
        let own = match agent_id {
            Some(id)
                if !store::agents::lock_agent(txn, id).await?
                    && !store::agents::list_own_heaps_locking(txn, id).await?.is_empty() =>
            {
                Some(id)
            }
            _ => None,
        };
        let (added, name) = match own {
            Some(id) => {
                let name = store::agents::list_agents(txn, principal.user_id)
                    .await?
                    .into_iter()
                    .find(|agent| agent.id == id)
                    .map(|agent| agent.name);
                (store::agents::add_own_heap(txn, id, heap_id, now).await?, name)
            }
            None => (
                store::agent_heaps::add_agent_heap(txn, principal.user_id, heap_id, now).await?,
                None,
            ),
        };
        if added {
            let entry = self.agent_heap_entry(
                principal,
                personal_team,
                principal.user_id,
                AuditAction::AgentHeapAdded,
                heap_id,
                name.as_ref().map(DeviceName::as_str),
                now,
            );
            store::audit::insert_audit_entry(txn, &entry).await?;
        }
        Ok(())
    }

    /// The `agent_heap_added` or `agent_heap_removed` entry for `user_id`'s set, or for the own set of their agent named
    /// `agent`, in their personal team, by `actor`.
    #[allow(clippy::too_many_arguments)] // Every one differs between the callers.
    fn agent_heap_entry(
        &self,
        actor: Principal,
        personal_team: TeamId,
        user_id: UserId,
        action: AuditAction,
        heap_id: HeapId,
        agent: Option<&str>,
        now: Timestamp,
    ) -> NewAuditEntry {
        let (before, after) = match action {
            AuditAction::AgentHeapAdded => (None, Some(heap_id.to_string())),
            _ => (Some(heap_id.to_string()), None),
        };
        let mut diff = json!({ AuditField::HeapId.code(): { "before": before, "after": after } });
        if let Some(agent) = agent {
            diff[AuditField::Agent.code()] = json!(agent);
        }
        self.team_audit_entry(
            actor,
            personal_team,
            action,
            EntityType::User,
            *user_id.as_uuid(),
            diff,
            now,
        )
    }

    /// Ends the turn of a run whose heap is outside its holder's agent heaps, if the run's end left it open: taken
    /// back as the holder, with `agent_heap_removed`. Says whether it took it back. The caller holds the heap's lock
    /// and has written the run's end, the turn's only unended run (a claim never starts a second).
    pub(crate) async fn release_if_outside_agent_heaps(
        &self,
        txn: &impl ConnectionTrait,
        heap: &Heap,
        turn: &Turn,
        now: Timestamp,
    ) -> Result<bool, ServiceError> {
        let Some(holder) = turn.opened_by else {
            return Ok(false);
        };
        if takes_work_from(txn, holder, heap.id).await? {
            return Ok(false);
        }
        let holder = Principal {
            user_id: holder,
            run: None,
            review: None,
            source: None,
        };
        self.take_back_turn(txn, heap, holder, turn, TakeBackWhy::AgentHeapRemoved, now)
            .await
    }

    /// The heaps outside `user_id`'s [`person_reach`] where they hold an open turn whose run has lapsed: what
    /// their claim sweeps (see [`Services::claim_run`]). Plain reads, ordered by heap ID: the caller locks them and
    /// reads again. Runs on every claim; reading the person's open turns assumes they hold few, and that the turns
    /// table stays small enough to scan by opener.
    pub(crate) async fn heaps_with_lapsed_turns_outside(
        &self,
        db: &impl ConnectionTrait,
        user_id: UserId,
        now: Timestamp,
    ) -> Result<Vec<HeapId>, ServiceError> {
        let effective: HashSet<HeapId> = person_reach(db, user_id, false)
            .await?
            .into_iter()
            .map(|heap| heap.id)
            .collect();
        let outside: Vec<(HeapId, Turn)> = store::turns::list_open_turns_opened_by(db, user_id, None)
            .await?
            .into_iter()
            .filter(|(heap_id, _)| !effective.contains(heap_id))
            .collect();
        if outside.is_empty() {
            return Ok(Vec::new());
        }
        let turn_ids: Vec<TurnId> = outside.iter().map(|(_, turn)| turn.id).collect();
        let lapsed: HashSet<TurnId> = store::runs::list_unended_runs_for_turns(db, &turn_ids, false)
            .await?
            .into_iter()
            .filter(|run| run.is_lapsed(now))
            .map(|run| run.turn_id)
            .collect();
        let mut heaps: Vec<HeapId> = outside
            .into_iter()
            .filter(|(_, turn)| lapsed.contains(&turn.id))
            .map(|(heap_id, _)| heap_id)
            .collect();
        heaps.sort();
        heaps.dedup();
        Ok(heaps)
    }

    /// Writes the lapsed runs of the open turns `user_id` holds in `heaps`, read again under their locks, which the
    /// caller holds: [`Services::end_lapsed_run`] takes back each turn left outside their agent heaps with no live run.
    pub(crate) async fn sweep_lapsed_turns_outside(
        &self,
        txn: &impl ConnectionTrait,
        user_id: UserId,
        heaps: &[Heap],
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        if heaps.is_empty() {
            return Ok(());
        }
        let heap_ids: Vec<HeapId> = heaps.iter().map(|heap| heap.id).collect();
        let mut heap_of: HashMap<TurnId, &Heap> = HashMap::new();
        for (heap_id, turn) in store::turns::list_open_turns_in_heaps(txn, &heap_ids, true).await? {
            if turn.opened_by == Some(user_id)
                && let Some(heap) = heaps.iter().find(|heap| heap.id == heap_id)
            {
                heap_of.insert(turn.id, heap);
            }
        }
        let turn_ids: Vec<TurnId> = heap_of.keys().copied().collect();
        for run in store::runs::list_unended_runs_for_turns(txn, &turn_ids, true).await? {
            if run.is_lapsed(now) {
                self.end_lapsed_run(txn, heap_of[&run.turn_id], &run, now).await?;
            }
        }
        Ok(())
    }

    /// Takes back the open turns `user_id` opened, in the heaps of `team` or in any heap with `None`, running or
    /// not, with `access_lost`. Their agent heaps stay. `actor` is the principal recorded on the entries.
    ///
    /// Each turn is taken back under its heap's lock, read again there: one that changed is skipped. The callers
    /// hold team or personal-team locks, or none at startup, and may call this for several users in one transaction,
    /// so heap locks aren't taken in one order across it. That is accepted on these rare paths: a deadlock aborts one
    /// transaction and leaves nothing half-done (at startup, the server stops and a restart retries).
    pub(crate) async fn take_back_open_turns(
        &self,
        txn: &impl ConnectionTrait,
        user_id: UserId,
        team: Option<TeamId>,
        actor: Principal,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let mut open = store::turns::list_open_turns_opened_by(txn, user_id, team).await?;
        open.sort_by_key(|(heap_id, turn)| (*heap_id, turn.id));
        for (heap_id, listed) in open {
            let Some(heap) = store::heaps::lock_heap(txn, heap_id).await? else {
                continue;
            };
            let Some(turn) = store::turns::find_open_turn_locking(txn, listed.item_id).await? else {
                continue;
            };
            if turn.id != listed.id {
                continue;
            }
            self.take_back_turn(txn, &heap, actor, &turn, TakeBackWhy::AccessLost, now)
                .await?;
        }
        Ok(())
    }

    /// Takes back the open turns `user_id` opened, in the heaps of `team` or in any heap with `None`, running or
    /// not, with `access_lost`, and takes those heaps out of their set (every heap with `None`), each with an
    /// `agent_heap_removed` entry in their personal team. `actor` is the principal recorded on the entries.
    ///
    /// The turns are taken back as [`Self::take_back_open_turns`] does. It takes no personal-team lock, since the
    /// update is idempotent.
    pub(crate) async fn release_lost_access(
        &self,
        txn: &impl ConnectionTrait,
        user_id: UserId,
        team: Option<TeamId>,
        actor: Principal,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        self.take_back_open_turns(txn, user_id, team, actor, now).await?;
        let user = store::users::find_user(txn, user_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let personal_team = self.load_personal_team(txn, &user).await?;
        let stored = store::agent_heaps::list_agent_heaps(txn, user_id).await?;
        let in_team: Vec<HeapId> = match team {
            None => stored,
            Some(team) => store::heaps::find_heaps(txn, &stored)
                .await?
                .into_iter()
                .filter(|heap| heap.team_id == team)
                .map(|heap| heap.id)
                .collect(),
        };
        for heap_id in in_team {
            if store::agent_heaps::remove_agent_heap(txn, user_id, heap_id, now).await? {
                let entry = self.agent_heap_entry(
                    actor,
                    personal_team,
                    user_id,
                    AuditAction::AgentHeapRemoved,
                    heap_id,
                    None,
                    now,
                );
                store::audit::insert_audit_entry(txn, &entry).await?;
            }
        }
        Ok(())
    }

    /// The heaps in the default set, or in the own set of `agent`, that are of teams the caller is a member of now.
    async fn load_agent_heaps(
        &self,
        db: &impl ConnectionTrait,
        principal: Principal,
        agent: Option<AgentId>,
    ) -> Result<Vec<AgentHeap>, ServiceError> {
        let ids = match agent {
            None => store::agent_heaps::list_agent_heaps(db, principal.user_id).await?,
            Some(id) => store::agents::list_own_heaps(db, id).await?,
        };
        let teams: Vec<Team> = store::teams::list_teams_for_user(db, principal.user_id)
            .await?
            .into_iter()
            .map(|(team, _)| team)
            .collect();
        let mut held: HashMap<HeapId, u32> = HashMap::new();
        for (heap_id, _) in store::turns::list_open_turns_opened_by(db, principal.user_id, None).await? {
            *held.entry(heap_id).or_default() += 1;
        }
        let mut heaps: Vec<AgentHeap> = store::heaps::find_heaps(db, &ids)
            .await?
            .into_iter()
            .filter_map(|heap| {
                let team = teams.iter().find(|team| team.id == heap.team_id)?.clone();
                let held = held.get(&heap.id).copied().unwrap_or(0);
                Some(AgentHeap { heap, team, held })
            })
            .collect();
        heaps.sort_by(|a, b| {
            (a.team.slug.as_str(), a.heap.slug.as_str()).cmp(&(b.team.slug.as_str(), b.heap.slug.as_str()))
        });
        Ok(heaps)
    }
}

/// Takes one occurrence of `heap_id` out of `heaps`, which holds a heap once for each set it is in.
fn remove_one(heaps: &mut Vec<HeapId>, heap_id: HeapId) {
    if let Some(at) = heaps.iter().position(|&id| id == heap_id) {
        heaps.swap_remove(at);
    }
}
