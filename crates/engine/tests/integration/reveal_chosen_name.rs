//! Chosen names are tested against just the cards disclosed in this resolution.
use crate::support::shared_card_db;
use engine::game::combat::AttackTarget;
use engine::game::object_reads::Reader;
use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::game::scenario_db::GameScenarioDbExt;
use engine::types::ability::{ChoiceType, TargetRef};
use engine::types::actions::GameAction;
use engine::types::events::{GameEvent, PlayerActionKind};
use engine::types::game_state::{
    CastPaymentMode, GameRng, PersistedGameState, PersistedRestoreFinalization, StackEntryKind,
    WaitingFor,
};
use engine::types::identifiers::ObjectId;
use engine::types::mana::{ManaType, ManaUnit};
use engine::types::phase::Phase;
use engine::types::player::PlayerId;
use engine::types::zones::Zone;

const BOLT: &str = "Lightning Bolt";

fn start(scenario: GameScenario) -> GameRunner {
    let mut runner = scenario.build();
    runner.state_mut().all_card_names = shared_card_db().unwrap().card_names();
    runner
}

// CR 608.2d + CR 117.2e: the name is chosen on resolution. The same
// action discloses the hand without an intervening priority window.
fn name_card(runner: &mut GameRunner, name: &str, hand: &[ObjectId]) -> Vec<GameEvent> {
    runner.resolve_top();
    let events = answer_name(runner, name);
    assert_eq!(
        disclosures(&events),
        if hand.is_empty() {
            vec![]
        } else {
            vec![(P1, hand)]
        }
    );
    assert!(hand
        .iter()
        .all(|id| runner.state().objects[id].zone == Zone::Hand));
    events
}

fn answer_name(runner: &mut GameRunner, name: &str) -> Vec<GameEvent> {
    assert!(
        matches!(
            runner.state().waiting_for,
            WaitingFor::NamedChoice {
                player: P0,
                choice_type: ChoiceType::CardName { .. },
                ..
            }
        ),
        "{:?}",
        runner.state().waiting_for
    );
    assert!(runner.state().named_card_name_this_resolution.is_none());
    let events = runner
        .act(GameAction::ChooseOption {
            choice: name.into(),
        })
        .unwrap()
        .events;
    let named = events.iter().position(|e| matches!(e, GameEvent::CardNamed { player_id: P0, name: answer, .. } if answer == name)).unwrap();
    assert!(disclosures(&events[..named]).is_empty());
    events
}

fn disclosures(events: &[GameEvent]) -> Vec<(PlayerId, &[ObjectId])> {
    events
        .iter()
        .filter_map(|e| match e {
            GameEvent::CardsRevealed {
                player, card_ids, ..
            } => Some((*player, card_ids.as_slice())),
            _ => None,
        })
        .collect()
}

fn library_actions(events: &[GameEvent]) -> Vec<(PlayerId, PlayerActionKind)> {
    events
        .iter()
        .filter_map(|e| match e {
            GameEvent::PlayerPerformedAction {
                player_id,
                action:
                    action @ (PlayerActionKind::SearchedLibrary
                    | PlayerActionKind::ShuffledLibrary),
                ..
            } => Some((*player_id, *action)),
            _ => None,
        })
        .collect()
}

fn moved_from_library(e: &GameEvent) -> bool {
    matches!(
        e,
        GameEvent::ZoneChanged {
            from: Some(Zone::Library),
            ..
        }
    )
}

fn settled(runner: &GameRunner) {
    assert!(runner.state().stack.is_empty());
    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "{:?}",
        runner.state().waiting_for
    );
}

// CR 601.2c + CR 608.2b + CR 701.6a: counter only the announced
// spell, even with another legal spell above it on the stack.
fn denied(opponent: &[&str], countered: bool) {
    let db = shared_card_db().unwrap();
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let mana = |color| ManaUnit::new(color, ObjectId(0), false, vec![]);
    scenario.with_mana_pool(P0, vec![mana(ManaType::Blue), mana(ManaType::Red)]);
    scenario.with_mana_pool(P1, vec![mana(ManaType::Red)]);
    let shock = scenario.add_real_card(P1, "Shock", Zone::Hand, db);
    let other = scenario.add_real_card(P0, "Shock", Zone::Hand, db);
    let denied = scenario.add_real_card(P0, "Denied!", Zone::Hand, db);
    scenario.add_real_card(P0, BOLT, Zone::Hand, db);
    let hand: Vec<_> = opponent
        .iter()
        .map(|name| scenario.add_real_card(P1, name, Zone::Hand, db))
        .collect();
    let mut runner = start(scenario);
    runner.act(GameAction::PassPriority).unwrap();
    runner.cast(shock).target_player(P0).commit();
    runner.act(GameAction::PassPriority).unwrap();
    runner.cast(other).target_player(P1).commit();
    runner.cast(denied).target_object(shock).commit();
    assert_eq!(runner.state().stack.len(), 3);
    name_card(&mut runner, BOLT, &hand);
    assert!(matches!(
        runner.state().waiting_for,
        WaitingFor::Priority { .. }
    ));
    let pending: Vec<_> = runner.state().stack.iter().map(|e| e.source_id).collect();
    assert_eq!(
        pending,
        if countered {
            vec![other]
        } else {
            vec![shock, other]
        }
    );
    assert_eq!(
        runner.state().objects[&shock].zone,
        if countered {
            Zone::Graveyard
        } else {
            Zone::Stack
        }
    );
    runner.advance_until_stack_empty();
    settled(&runner);
    assert_eq!(runner.life(P0), if countered { 20 } else { 18 });
    assert_eq!(runner.life(P1), 18);
}

#[test]
fn denied_second_card_matches() {
    denied(&["Forest", BOLT], true);
}

#[test]
fn denied_only_caster_has_name() {
    denied(&["Forest"], false);
}

#[test]
fn denied_empty_hand() {
    denied(&[], false);
}

// CR 400.7 + CR 701.20b: a creature card just returned to hand is read as it
// is in the revealed hand, not from the permanent it was.
#[test]
fn blood_oath_counts_a_creature_just_returned_to_hand() {
    let db = shared_card_db().unwrap();
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let mana = |color| ManaUnit::new(color, ObjectId(0), false, vec![]);
    scenario.with_mana_pool(
        P0,
        [vec![mana(ManaType::Blue)], vec![mana(ManaType::Red); 4]].concat(),
    );
    let bears = scenario.add_real_card(P1, "Grizzly Bears", Zone::Battlefield, db);
    let forest = scenario.add_real_card(P1, "Forest", Zone::Hand, db);
    let unsummon = scenario.add_real_card(P0, "Unsummon", Zone::Hand, db);
    let oath = scenario.add_real_card(P0, "Blood Oath", Zone::Hand, db);
    let mut runner = start(scenario);
    runner.cast(unsummon).target_object(bears).resolve();
    assert_eq!(runner.state().objects[&bears].zone, Zone::Hand);
    runner.cast(oath).target_player(P1).commit();
    runner.resolve_top();
    assert!(
        matches!(
            runner.state().waiting_for,
            WaitingFor::NamedChoice {
                player: P0,
                choice_type: ChoiceType::CardType { .. },
                ..
            }
        ),
        "{:?}",
        runner.state().waiting_for
    );
    let events = runner
        .act(GameAction::ChooseOption {
            choice: "Creature".into(),
        })
        .unwrap()
        .events;
    let shown = disclosures(&events);
    let [(P1, hand)] = shown.as_slice() else {
        panic!("{shown:?}")
    };
    assert_eq!(hand.len(), 2);
    assert!(hand.contains(&bears) && hand.contains(&forest));
    settled(&runner);
    assert_eq!(runner.life(P1), 17);
}

struct Combat {
    runner: GameRunner,
    source: ObjectId,
    flyer: ObjectId,
    bounce: ObjectId,
    hand: Vec<ObjectId>,
}

impl Combat {
    fn new(cards: &[&str]) -> Self {
        Self::with_setup(cards, |_| {})
    }

    fn with_setup(cards: &[&str], setup: impl FnOnce(&mut GameScenario)) -> Self {
        let db = shared_card_db().unwrap();
        let mut scenario = GameScenario::new();
        scenario.at_phase(Phase::PreCombatMain);
        let source = scenario.add_real_card(P0, "Isperia the Inscrutable", Zone::Battlefield, db);
        scenario.with_library_top(P1, &["Forest", "Forest"]);
        scenario.with_library_top(P0, &["Island", "Island", "Island"]);
        scenario.add_basic_land(P0, engine::types::mana::ManaColor::Blue);
        let bounce = scenario.add_real_card(P0, "Unsummon", Zone::Hand, db);
        scenario.add_real_card(P0, "Grizzly Bears", Zone::Library, db);
        let flyer = scenario.add_real_card(P0, "Serra Angel", Zone::Library, db);
        let hand = cards
            .iter()
            .map(|name| scenario.add_real_card(P1, name, Zone::Hand, db))
            .collect();
        setup(&mut scenario);
        Self {
            runner: start(scenario),
            source,
            flyer,
            bounce,
            hand,
        }
    }

    fn advance_to_main(&mut self, player: PlayerId) {
        for _ in 0..40 {
            let state = self.runner.state();
            if state.active_player == player && state.phase == Phase::PreCombatMain {
                break;
            }
            match state.waiting_for {
                WaitingFor::Priority { .. } => {
                    self.runner.pass_holding_team().unwrap();
                }
                WaitingFor::DeclareAttackers { .. } => {
                    self.runner.declare_attackers(&[]).unwrap();
                }
                ref other => panic!("unexpected turn prompt: {other:?}"),
            }
        }
        assert_eq!(self.runner.state().active_player, player);
        assert_eq!(self.runner.state().phase, Phase::PreCombatMain);
    }

    fn attack(&mut self) {
        Self::attack_with(&mut self.runner, self.source);
    }

    // CR 510.2: only actual combat damage should have put the trigger on the stack.
    fn attack_with(runner: &mut GameRunner, source: ObjectId) {
        let before = runner.life(P1);
        runner.advance_to_combat();
        runner
            .declare_attackers(&[(source, AttackTarget::Player(P1))])
            .unwrap();
        // Drive the current priority window without re-entering the
        // declare-attackers step. Stop before passing on the damage trigger.
        for _ in 0..16 {
            if !runner.state().stack.is_empty() {
                break;
            }
            match runner.state().waiting_for {
                WaitingFor::Priority { .. } => {
                    runner.pass_holding_team().unwrap();
                }
                WaitingFor::DeclareBlockers { .. } => {
                    runner.declare_blockers(&[]).unwrap();
                }
                ref other => panic!("unexpected combat prompt: {other:?}"),
            }
        }
        assert_eq!(runner.state().phase, Phase::CombatDamage);
        assert_eq!(runner.life(P1), before - 3);
        assert_eq!(runner.state().stack.len(), 1);
        assert_eq!(runner.state().stack[0].source_id, source);
    }

    // CR 701.23a + CR 701.23b + CR 701.24a: failing to find still
    // finishes the search, including the shuffle after any delivery.
    fn resolve(&mut self, name: &str, search: Option<Vec<ObjectId>>) {
        let runner = &mut self.runner;
        // After an earlier shuffle, the normal draw step may have drawn the flyer.
        let flyer_zone = runner.state().objects[&self.flyer].zone;
        let events = name_card(runner, name, &self.hand);
        assert!(!events.iter().any(moved_from_library));
        if let Some(cards) = search {
            assert_eq!(
                library_actions(&events),
                [(P0, PlayerActionKind::SearchedLibrary)]
            );
            assert_eq!(
                runner.state().named_card_name_this_resolution.as_deref(),
                Some(name)
            );
            assert!(
                matches!(&runner.state().waiting_for, WaitingFor::SearchChoice {
                player: P0, library_owner: Some(P0), cards, count: 1, reveal: true, allows_partial_find: true, ..
            } if cards == &[self.flyer]),
                "{:?}",
                runner.state().waiting_for
            );
            let found = !cards.is_empty();
            let tail = runner
                .act(GameAction::SelectCards { cards })
                .unwrap()
                .events;
            assert_eq!(
                library_actions(&tail),
                [(P0, PlayerActionKind::ShuffledLibrary)]
            );
            if found {
                assert_eq!(disclosures(&tail), [(P0, &[self.flyer][..])]);
                let reveal = tail
                    .iter()
                    .position(|e| matches!(e, GameEvent::CardsRevealed { .. }))
                    .unwrap();
                let delivery = tail.iter().position(|e| matches!(e, GameEvent::ZoneChanged { object_id, from: Some(Zone::Library), to: Zone::Hand, .. } if *object_id == self.flyer)).unwrap();
                let shuffle = tail
                    .iter()
                    .position(|e| {
                        matches!(
                            e,
                            GameEvent::PlayerPerformedAction {
                                action: PlayerActionKind::ShuffledLibrary,
                                ..
                            }
                        )
                    })
                    .unwrap();
                assert!(reveal < delivery && delivery < shuffle);
                assert_eq!(runner.state().objects[&self.flyer].zone, Zone::Hand);
            } else {
                assert!(disclosures(&tail).is_empty() && !tail.iter().any(moved_from_library));
                assert_eq!(runner.state().objects[&self.flyer].zone, Zone::Library);
            }
        } else {
            assert!(library_actions(&events).is_empty());
            assert_eq!(runner.state().objects[&self.flyer].zone, flyer_zone);
        }
        settled(runner);
    }
}

#[test]
fn isperia_delivers_then_shuffles() {
    let mut game = Combat::new(&["Forest", BOLT]);
    game.attack();
    game.resolve(BOLT, Some(vec![game.flyer]));
}

// CR 701.23a + CR 608.2c: with no eligible card, the search and
// subsequent shuffle both finish in the naming action.
#[test]
fn isperia_no_flyer_shuffles_without_a_search_choice() {
    let db = shared_card_db().unwrap();
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let source = scenario.add_real_card(P0, "Isperia the Inscrutable", Zone::Battlefield, db);
    let bolt = scenario.add_real_card(P1, BOLT, Zone::Hand, db);
    scenario.add_real_card(P0, "Grizzly Bears", Zone::Library, db);
    scenario.add_real_card(P0, "Forest", Zone::Library, db);
    let mut runner = start(scenario);
    Combat::attack_with(&mut runner, source);
    let events = name_card(&mut runner, BOLT, &[bolt]);
    assert_eq!(
        library_actions(&events),
        [
            (P0, PlayerActionKind::SearchedLibrary),
            (P0, PlayerActionKind::ShuffledLibrary),
        ]
    );
    assert!(!events.iter().any(moved_from_library));
    settled(&runner);
}

#[test]
fn isperia_miss() {
    let mut game = Combat::new(&["Forest"]);
    game.attack();
    game.resolve(BOLT, None);
}

#[test]
fn isperia_empty_hand() {
    let mut game = Combat::new(&[]);
    game.attack();
    game.resolve(BOLT, None);
}

// CR 707.2 + CR 400.7 + CR 701.20b: the returned card is revealed
// in hand with its own name, not the name it copied on the battlefield.
#[test]
fn isperia_reveals_returned_clone() {
    for name in ["Clone", "Isperia the Inscrutable"] {
        let mut game = Combat::with_setup(&["Clone"], |scenario| {
            scenario.with_mana_pool(
                P1,
                vec![ManaUnit::new(ManaType::Blue, ObjectId(0), false, vec![]); 4],
            );
        });
        let clone = game.hand[0];
        let runner = &mut game.runner;
        runner.state_mut().active_player = P1;
        runner.state_mut().priority_player = P1;
        runner.state_mut().waiting_for = WaitingFor::Priority { player: P1 };
        runner
            .cast(clone)
            .replacement_choice(0)
            .copy_target(game.source)
            .resolve();
        settled(runner);
        assert_eq!(
            runner.state().objects[&clone].name,
            "Isperia the Inscrutable"
        );
        game.advance_to_main(P0);
        game.attack();
        game.runner.cast(game.bounce).target_object(clone).commit();
        game.runner.resolve_top();
        assert_eq!(game.runner.state().objects[&clone].zone, Zone::Hand);
        assert_eq!(game.runner.state().objects[&clone].name, "Clone");
        assert_eq!(game.runner.state().stack.len(), 1);
        game.resolve(name, (name == "Clone").then_some(vec![game.flyer]));
    }
}

// CR 709.4a + CR 712.8a: both split names exist in hand, but only
// the front name of a double-faced card does.
#[test]
fn isperia_reveals_split_and_double_faced_cards() {
    for (front, other, hit) in [
        ("Delver of Secrets", "Insectile Aberration", false),
        ("Fire", "Ice", true),
    ] {
        let mut game = Combat::new(&[front]);
        let card = &game.runner.state().objects[&game.hand[0]];
        assert_eq!(card.back_face.as_ref().unwrap().name, other);
        game.attack();
        game.resolve(other, hit.then_some(vec![game.flyer]));
    }
}

// CR 113.7a: returning the source to hand cannot invalidate its trigger.
#[test]
fn isperia_removed_before_naming() {
    let mut game = Combat::new(&[BOLT]);
    game.attack();
    game.runner
        .cast(game.bounce)
        .target_object(game.source)
        .commit();
    game.runner.resolve_top();
    assert_eq!(game.runner.state().objects[&game.source].zone, Zone::Hand);
    assert_eq!(game.runner.state().stack.len(), 1);
    game.resolve(BOLT, Some(vec![game.flyer]));
}

// CR 201.2a + CR 608.2d: the second answer supersedes the first.
// A legal failure to find leaves the flyer available for the second search.
#[test]
fn isperia_failed_find_shuffles_and_next_trigger_uses_new_name() {
    let mut game = Combat::new(&[BOLT]);
    game.attack();
    game.resolve(BOLT, Some(vec![]));
    for player in [P1, P0] {
        game.advance_to_main(player);
    }
    game.hand = game.runner.state().players[1]
        .hand
        .iter()
        .copied()
        .collect();
    assert!(game
        .hand
        .iter()
        .any(|id| game.runner.state().objects[id].name == BOLT));
    assert!(game
        .hand
        .iter()
        .all(|id| game.runner.state().objects[id].name != "Shock"));
    game.attack();
    game.resolve("Shock", None);
}

const SCROLL: &str = "Cursed Scroll";
const MAGUS: &str = "Magus of the Scroll";
const LOCKBOX: &str = "Diviner's Lockbox";
const KIKI: &str = "Kiki-Jiki, Mirror Breaker";

/// P0's activated `source`, `hand` as P0's whole hand, and enough mana for two
/// activations with a two-mana response.
struct Table {
    runner: GameRunner,
    source: ObjectId,
    hand: Vec<ObjectId>,
}

impl Table {
    fn new(source: &str, hand: &[&str]) -> Self {
        Self::with_setup(source, hand, |_| {})
    }

    fn with_setup(source: &str, hand: &[&str], setup: impl FnOnce(&mut GameScenario)) -> Self {
        let db = shared_card_db().unwrap();
        let mut scenario = GameScenario::new();
        scenario.at_phase(Phase::PreCombatMain);
        let mana = |color| ManaUnit::new(color, ObjectId(0), false, vec![]);
        scenario.with_mana_pool(
            P0,
            [vec![mana(ManaType::Red); 10], vec![mana(ManaType::Blue); 2]].concat(),
        );
        scenario.with_mana_pool(P1, vec![mana(ManaType::Red); 2]);
        let source = scenario.add_real_card(P0, source, Zone::Battlefield, db);
        let hand = hand
            .iter()
            .map(|name| scenario.add_real_card(P0, name, Zone::Hand, db))
            .collect();
        setup(&mut scenario);
        Self {
            runner: start(scenario),
            source,
            hand,
        }
    }

    fn activate(&mut self, target: Option<TargetRef>) {
        activate(&mut self.runner, self.source, target);
    }

    /// Skip to a later activation without playing out the turns in between.
    fn untap(&mut self) {
        let source = self
            .runner
            .state_mut()
            .objects
            .get_mut(&self.source)
            .unwrap();
        assert!(source.tapped);
        source.tapped = false;
    }

    /// Resolve the activation, answer `name`, and return the one disclosed card.
    fn name(&mut self, name: &str) -> Option<ObjectId> {
        self.runner.resolve_top();
        self.answer(name)
    }

    fn answer(&mut self, name: &str) -> Option<ObjectId> {
        let events = answer_name(&mut self.runner, name);
        settled(&self.runner);
        match disclosures(&events).as_slice() {
            [] => None,
            [(P0, [card])] => Some(*card),
            other => panic!("{other:?}"),
        }
    }
}

// CR 602.2b + CR 601.2c: the target is announced now. The name is not.
fn activate(runner: &mut GameRunner, source: ObjectId, target: Option<TargetRef>) {
    let depth = runner.state().stack.len();
    runner
        .act(GameAction::ActivateAbility {
            source_id: source,
            ability_index: 0,
            payment_mode: CastPaymentMode::Auto,
        })
        .unwrap();
    // A sole legal target is announced without a prompt.
    if matches!(
        runner.state().waiting_for,
        WaitingFor::TargetSelection { .. }
    ) {
        runner
            .act(GameAction::ChooseTarget {
                target: target.clone(),
            })
            .unwrap();
    }
    assert!(
        matches!(
            runner.state().waiting_for,
            WaitingFor::Priority { player: P0 }
        ),
        "{:?}",
        runner.state().waiting_for
    );
    assert_eq!(runner.state().stack.len(), depth + 1);
    let entry = runner.state().stack.last().unwrap();
    assert_eq!(entry.source_id, source);
    let StackEntryKind::ActivatedAbility { ability, .. } = &entry.kind else {
        panic!("{:?}", entry.kind);
    };
    let announced: Vec<_> = std::iter::successors(Some(&**ability), |a| a.sub_ability.as_deref())
        .flat_map(|a| a.targets.iter().cloned())
        .collect();
    assert_eq!(announced, target.into_iter().collect::<Vec<_>>());
}

const FACE: Option<TargetRef> = Some(TargetRef::Player(P1));

// CR 201.2a + CR 608.2c + CR 701.20a: one card is revealed however many cards
// the hand holds, and it decides the damage.
#[test]
fn scroll_and_magus_match_in_a_hand_of_three() {
    for source in [SCROLL, MAGUS] {
        let mut table = Table::new(source, &[BOLT, BOLT, BOLT]);
        table.activate(FACE);
        let shown = table.name(BOLT).unwrap();
        assert!(table.hand.contains(&shown));
        assert_eq!(table.runner.life(P1), 18, "{source}");
        assert_eq!(table.runner.life(P0), 20);
        assert!(table
            .hand
            .iter()
            .all(|id| table.runner.state().objects[id].zone == Zone::Hand));
    }
}

#[test]
fn scroll_and_magus_mismatch() {
    for source in [SCROLL, MAGUS] {
        let mut table = Table::new(source, &["Forest", BOLT]);
        table.activate(FACE);
        let shown = table.name("Shock").unwrap();
        assert!(table.hand.contains(&shown));
        assert_eq!(table.runner.life(P1), 20, "{source}");
    }
}

// CR 701.20a: only the disclosed card counts, not the rest of the hand.
#[test]
fn scroll_reads_the_random_card_and_not_the_hand() {
    let mut outcomes = [false; 2];
    for seed in 0..32 {
        let mut table = Table::new(SCROLL, &[BOLT, "Forest"]);
        table.runner.state_mut().rng = GameRng::seed_from_u64(seed);
        table.activate(FACE);
        let matched = table.name(BOLT).unwrap() == table.hand[0];
        assert_eq!(
            table.runner.life(P1),
            if matched { 18 } else { 20 },
            "seed {seed}"
        );
        outcomes[usize::from(matched)] = true;
    }
    assert_eq!(outcomes, [true; 2]);
}

// Ruling: with no card in hand you still name one, reveal none, and deal no
// damage. The earlier activation's reveal is not this one's.
#[test]
fn scroll_with_an_empty_hand_ignores_the_previous_reveal() {
    let mut table = Table::new(SCROLL, &[BOLT]);
    let bolt = table.hand[0];
    table.activate(FACE);
    assert_eq!(table.name(BOLT), Some(bolt));
    assert_eq!(table.runner.life(P1), 18);
    table.runner.cast(bolt).target_player(P1).resolve();
    assert_eq!(table.runner.life(P1), 15);
    assert!(table.runner.state().players[0].hand.is_empty());
    assert!(table
        .runner
        .state()
        .tracked_object_sets
        .values()
        .any(|set| set.as_slice() == [bolt]));
    table.untap();
    table.activate(FACE);
    assert_eq!(table.name(BOLT), None);
    assert_eq!(table.runner.life(P1), 15);
}

// CR 601.2c + CR 602.2b: the damage goes to the creature announced on
// activation, not to the revealed card or a later choice.
#[test]
fn scroll_damages_the_announced_creature() {
    let mut angel = None;
    let mut table = Table::with_setup(SCROLL, &[BOLT], |scenario| {
        let db = shared_card_db().unwrap();
        angel = Some(scenario.add_real_card(P1, "Serra Angel", Zone::Battlefield, db));
    });
    let angel = angel.unwrap();
    table.activate(Some(TargetRef::Object(angel)));
    assert_eq!(table.name(BOLT), Some(table.hand[0]));
    assert_eq!(
        table.runner.state().objects[&angel].damage_marked(Reader::Outside),
        2
    );
    assert_eq!(table.runner.life(P1), 20);
}

// CR 608.2b: with its only target gone, the ability doesn't resolve.
#[test]
fn scroll_with_an_illegal_target_does_not_resolve() {
    let mut angel = None;
    let mut table = Table::with_setup(SCROLL, &[BOLT, "Unsummon"], |scenario| {
        let db = shared_card_db().unwrap();
        angel = Some(scenario.add_real_card(P1, "Serra Angel", Zone::Battlefield, db));
    });
    let angel = angel.unwrap();
    table.activate(Some(TargetRef::Object(angel)));
    let unsummon = table.hand[1];
    table.runner.cast(unsummon).target_object(angel).commit();
    table.runner.resolve_top();
    assert_eq!(table.runner.state().objects[&angel].zone, Zone::Hand);
    assert_eq!(table.runner.state().stack.len(), 1);
    table.runner.resolve_top();
    settled(&table.runner);
    assert!(table
        .runner
        .state()
        .named_card_name_this_resolution
        .is_none());
    assert_eq!(table.runner.life(P0), 20);
    assert_eq!(table.runner.life(P1), 20);
}

// CR 113.7a: destroying the source doesn't affect the activated ability.
// CR 609.3: Diviner's Lockbox can't be sacrificed then, but its cards are drawn.
#[test]
fn a_destroyed_source_still_finishes_its_ability() {
    let mut scroll = Table::new(SCROLL, &[BOLT, "Shatter"]);
    scroll.activate(FACE);
    shatter_source(&mut scroll);
    assert_eq!(scroll.name(BOLT), Some(scroll.hand[0]));
    assert_eq!(scroll.runner.life(P1), 18);

    let mut lockbox = Table::with_setup(LOCKBOX, &["Shatter"], stack_library);
    lockbox.activate(None);
    shatter_source(&mut lockbox);
    assert!(lockbox.name("Island").is_some());
    assert_eq!(lockbox.runner.state().players[0].hand.len(), 3);
}

fn shatter_source(table: &mut Table) {
    let shatter = *table.hand.last().unwrap();
    table
        .runner
        .cast(shatter)
        .target_object(table.source)
        .commit();
    table.runner.resolve_top();
    assert_eq!(
        table.runner.state().objects[&table.source].zone,
        Zone::Graveyard
    );
    assert_eq!(table.runner.state().stack.len(), 1);
}

// CR 400.7 + CR 707.2: the revealed card has its own name in hand, not the
// name it copied on the battlefield.
#[test]
fn scroll_reveals_a_returned_clone_by_its_own_name() {
    for (name, life) in [("Clone", 18), ("Grizzly Bears", 20)] {
        let mut bears = None;
        let mut table = Table::with_setup(SCROLL, &["Clone", "Unsummon"], |scenario| {
            let db = shared_card_db().unwrap();
            bears = Some(scenario.add_real_card(P1, "Grizzly Bears", Zone::Battlefield, db));
        });
        let [clone, unsummon] = table.hand[..] else {
            unreachable!()
        };
        table
            .runner
            .cast(clone)
            .replacement_choice(0)
            .copy_target(bears.unwrap())
            .resolve();
        assert_eq!(table.runner.state().objects[&clone].name, "Grizzly Bears");
        table.runner.cast(unsummon).target_object(clone).resolve();
        assert_eq!(table.runner.state().objects[&clone].zone, Zone::Hand);
        table.activate(FACE);
        assert_eq!(table.name(name), Some(clone));
        assert_eq!(table.runner.life(P1), life, "{name}");
    }
}

// CR 608.2d: each resolution uses the name announced in it.
#[test]
fn scroll_second_activation_uses_the_new_name() {
    let mut table = Table::new(SCROLL, &[BOLT]);
    table.activate(FACE);
    assert_eq!(table.name(BOLT), Some(table.hand[0]));
    assert_eq!(table.runner.life(P1), 18);
    table.untap();
    table.activate(FACE);
    assert_eq!(table.name("Shock"), Some(table.hand[0]));
    assert_eq!(table.runner.life(P1), 18);
}

fn stack_library(scenario: &mut GameScenario) {
    scenario.with_library_top(P0, &["Island", "Forest", "Forest", "Forest"]);
}

// CR 701.21a + ruling: the named top card is among the three cards drawn.
#[test]
fn lockbox_match_sacrifices_and_draws_three() {
    let mut table = Table::with_setup(LOCKBOX, &[], stack_library);
    let library = table.runner.state().players[0].library.clone();
    table.activate(None);
    assert_eq!(table.name("Island"), Some(library[0]));
    let state = table.runner.state();
    assert_eq!(state.objects[&table.source].zone, Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 3);
    assert!(state.players[0].hand.contains(&library[0]));
    assert_eq!(state.players[0].library.len(), 1);
}

// Ruling: on a mismatch the card remains on top of the library.
#[test]
fn lockbox_mismatch_leaves_everything_in_place() {
    let mut table = Table::with_setup(LOCKBOX, &[], stack_library);
    let library = table.runner.state().players[0].library.clone();
    table.activate(None);
    assert_eq!(table.name("Forest"), Some(library[0]));
    let state = table.runner.state();
    assert_eq!(state.objects[&table.source].zone, Zone::Battlefield);
    assert!(state.players[0].hand.is_empty());
    assert_eq!(state.players[0].library, library);
}

#[test]
fn lockbox_with_an_empty_library_draws_nothing() {
    let mut table = Table::new(LOCKBOX, &[]);
    assert!(table.runner.state().players[0].library.is_empty());
    table.activate(None);
    assert_eq!(table.name("Island"), None);
    let state = table.runner.state();
    assert_eq!(state.objects[&table.source].zone, Zone::Battlefield);
    assert!(!state.players[0].is_eliminated);
}

// CR 307.5 + CR 602.5d: Cursed Scroll can be activated in the opponent's main
// phase. Diviner's Lockbox can't.
#[test]
fn lockbox_activates_only_as_a_sorcery() {
    let activation = |source_id| GameAction::ActivateAbility {
        source_id,
        ability_index: 0,
        payment_mode: CastPaymentMode::Auto,
    };
    for (source, legal) in [(LOCKBOX, false), (SCROLL, true)] {
        let mut table = Table::with_setup(source, &[BOLT], stack_library);
        table.runner.state_mut().active_player = P1;
        table.runner.state_mut().priority_player = P1;
        table.runner.state_mut().waiting_for = WaitingFor::Priority { player: P1 };
        table.runner.act(GameAction::PassPriority).unwrap();
        assert!(matches!(
            table.runner.state().waiting_for,
            WaitingFor::Priority { player: P0 }
        ));
        let result = table.runner.act(activation(table.source));
        assert_eq!(result.is_ok(), legal, "{source}: {result:?}");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AtPrompt {
    Answer,
    SaveAndLoad,
}

// CR 113.7a + CR 608.2d + CR 704.5d: the token has ceased to exist when its
// ability resolves. The name announced then still decides the damage.
#[test]
fn a_ceased_magus_token_still_uses_the_announced_name() {
    for (name, life, at_prompt) in [
        (BOLT, 18, AtPrompt::Answer),
        ("Forest", 20, AtPrompt::Answer),
        (BOLT, 18, AtPrompt::SaveAndLoad),
    ] {
        let db = shared_card_db().unwrap();
        let (mut magus, mut shock) = (None, None);
        let mut table = Table::with_setup(KIKI, &[BOLT], |scenario| {
            magus = Some(scenario.add_real_card(P0, MAGUS, Zone::Battlefield, db));
            shock = Some(scenario.add_real_card(P1, "Shock", Zone::Hand, db));
        });
        table.activate(magus.map(TargetRef::Object));
        table.runner.advance_until_stack_empty();
        let state = table.runner.state();
        let token = *state
            .battlefield
            .iter()
            .find(|id| state.objects[id].is_token)
            .unwrap();
        assert_eq!(state.objects[&token].name, MAGUS);

        activate(&mut table.runner, token, FACE);
        table.runner.act(GameAction::PassPriority).unwrap();
        table
            .runner
            .cast(shock.unwrap())
            .target_object(token)
            .commit();
        table.runner.resolve_top();
        assert!(!table.runner.state().objects.contains_key(&token));
        assert_eq!(table.runner.state().stack.len(), 1);

        table.runner.resolve_top();
        if at_prompt == AtPrompt::SaveAndLoad {
            let saved = PersistedGameState::capture(table.runner.state().clone());
            let mut loaded =
                serde_json::from_value::<PersistedGameState>(serde_json::to_value(&saved).unwrap())
                    .unwrap()
                    .prepare_for_restore(PersistedRestoreFinalization::DeferUntilRehydrated)
                    .unwrap()
                    .finalize_after_rehydration(|_| Ok(()))
                    .unwrap();
            loaded.all_card_names = db.card_names();
            table.runner = GameRunner::from_state(loaded);
        }
        assert_eq!(table.answer(name), Some(table.hand[0]));
        assert_eq!(table.runner.life(P1), life, "{name}");
    }
}

// CR 113.7a + CR 400.7: the ability finishes after its source has left and
// returned as a new object. The new Diviner's Lockbox is not the one sacrificed.
#[test]
fn a_returned_source_is_a_new_object_to_the_earlier_ability() {
    fn flicker_source(source: &str, hand: &[&str]) -> Table {
        let mut land = None;
        let mut table = Table::with_setup(source, hand, |scenario| {
            stack_library(scenario);
            let db = shared_card_db().unwrap();
            land = Some(scenario.add_real_card(P0, "Mountain", Zone::Battlefield, db));
        });
        let before = table.runner.state().objects[&table.source].incarnation;
        table.activate((source == SCROLL).then_some(TargetRef::Player(P1)));
        let flicker = *table.hand.last().unwrap();
        table
            .runner
            .cast(flicker)
            .target_objects(&[table.source, land.unwrap()])
            .commit();
        table.runner.resolve_top();
        let returned = &table.runner.state().objects[&table.source];
        assert_eq!(returned.zone, Zone::Battlefield);
        assert_ne!(returned.incarnation, before);
        assert_eq!(table.runner.state().stack.len(), 1);
        table
    }

    for (name, life) in [(BOLT, 18), ("Forest", 20)] {
        let mut scroll = flicker_source(SCROLL, &[BOLT, "Ghostly Flicker"]);
        assert_eq!(scroll.name(name), Some(scroll.hand[0]));
        assert_eq!(scroll.runner.life(P1), life, "{name}");
    }

    let mut lockbox = flicker_source(LOCKBOX, &["Ghostly Flicker"]);
    assert!(lockbox.name("Island").is_some());
    let state = lockbox.runner.state();
    assert_eq!(state.objects[&lockbox.source].zone, Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), 3);
}

/// Word of Seizing in P1's hand, with the mana to cast it.
fn word_of_seizing(scenario: &mut GameScenario) -> ObjectId {
    let red = ManaUnit::new(ManaType::Red, ObjectId(0), false, vec![]);
    scenario.with_mana_pool(P1, vec![red; 5]);
    let db = shared_card_db().unwrap();
    scenario.add_real_card(P1, "Word of Seizing", Zone::Hand, db)
}

/// P1 takes the source of the waiting ability.
fn seize_source(table: &mut Table, word: ObjectId) {
    table.runner.act(GameAction::PassPriority).unwrap();
    table.runner.cast(word).target_object(table.source).commit();
    table.runner.resolve_top();
    assert_eq!(table.runner.state().objects[&table.source].controller, P1);
    assert_eq!(table.runner.state().stack.len(), 1);
}

// CR 701.21a: a player can't sacrifice a permanent they don't control. The
// ability's controller still draws (CR 609.3).
#[test]
fn a_lockbox_taken_by_an_opponent_is_not_sacrificed() {
    let mut word = None;
    let mut table = Table::with_setup(LOCKBOX, &[], |scenario| {
        stack_library(scenario);
        word = Some(word_of_seizing(scenario));
    });
    table.activate(None);
    seize_source(&mut table, word.unwrap());
    assert!(table.name("Island").is_some());
    let state = table.runner.state();
    assert_eq!(state.objects[&table.source].zone, Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), 3);
    assert!(state.players[1].hand.is_empty());
}

// CR 405.5 + CR 608.2d: two activations waiting on the stack each announce
// their own name when they resolve.
#[test]
fn scroll_untapped_in_response_names_a_card_for_each_activation() {
    let mut key = None;
    let mut table = Table::with_setup(SCROLL, &[BOLT], |scenario| {
        let db = shared_card_db().unwrap();
        key = Some(scenario.add_real_card(P0, "Voltaic Key", Zone::Battlefield, db));
    });
    table.activate(FACE);
    let scroll = table.source;
    activate(
        &mut table.runner,
        key.unwrap(),
        Some(TargetRef::Object(scroll)),
    );
    table.runner.resolve_top();
    table.activate(FACE);
    assert_eq!(table.runner.state().stack.len(), 2);

    table.runner.resolve_top();
    answer_name(&mut table.runner, BOLT);
    assert_eq!(table.runner.life(P1), 18);
    assert_eq!(table.runner.state().stack.len(), 1);
    assert_eq!(table.name("Shock"), Some(table.hand[0]));
    assert_eq!(table.runner.life(P1), 18);
}

// CR 709.4a: a split card in hand has both halves' names.
#[test]
fn scroll_matches_either_half_of_a_split_card() {
    for name in ["Fire", "Ice"] {
        let mut table = Table::new(SCROLL, &["Fire"]);
        table.activate(FACE);
        assert_eq!(table.name(name), Some(table.hand[0]));
        assert_eq!(table.runner.life(P1), 18, "{name}");
    }
}

// CR 701.20a: "your hand" is the activating player's, whoever controls the
// source when the ability resolves.
#[test]
fn a_scroll_taken_by_an_opponent_still_reveals_its_activators_hand() {
    let mut word = None;
    let mut table = Table::with_setup(SCROLL, &[BOLT], |scenario| {
        word = Some(word_of_seizing(scenario));
    });
    table.activate(FACE);
    seize_source(&mut table, word.unwrap());
    assert_eq!(table.name(BOLT), Some(table.hand[0]));
    assert_eq!(table.runner.life(P1), 18);
    assert_eq!(table.runner.life(P0), 20);
}

// CR 113.7a + CR 702.15c: the damage of a source that has died has lifelink if
// that source last had it.
#[test]
fn a_dead_magus_deals_damage_as_it_last_existed() {
    for (equipped, life) in [(true, 22), (false, 20)] {
        let (mut collar, mut shock) = (None, None);
        let mut table = Table::with_setup(MAGUS, &[BOLT], |scenario| {
            let db = shared_card_db().unwrap();
            collar = Some(scenario.add_real_card(P0, "Basilisk Collar", Zone::Battlefield, db));
            shock = Some(scenario.add_real_card(P1, "Shock", Zone::Hand, db));
        });
        let magus = table.source;
        if equipped {
            activate(
                &mut table.runner,
                collar.unwrap(),
                Some(TargetRef::Object(magus)),
            );
            table.runner.advance_until_stack_empty();
        }
        table.activate(FACE);
        table.runner.act(GameAction::PassPriority).unwrap();
        table
            .runner
            .cast(shock.unwrap())
            .target_object(magus)
            .commit();
        table.runner.resolve_top();
        assert_eq!(table.runner.state().objects[&magus].zone, Zone::Graveyard);
        assert_eq!(table.name(BOLT), Some(table.hand[0]));
        assert_eq!(table.runner.life(P1), 18);
        assert_eq!(table.runner.life(P0), life, "equipped: {equipped}");
    }
}

// CR 113.7a + CR 608.2d + CR 704.5d: the token is exiled as a cost and has
// ceased to exist before its ability resolves.
#[test]
fn a_ceased_stone_brain_token_searches_for_the_announced_name() {
    let (mut brain, mut bolt) = (None, None);
    let mut table = Table::with_setup("Cogwork Assembler", &[], |scenario| {
        let db = shared_card_db().unwrap();
        brain = Some(scenario.add_real_card(P1, "The Stone Brain", Zone::Battlefield, db));
        bolt = Some(scenario.add_real_card(P1, BOLT, Zone::Hand, db));
        scenario.add_real_card(P1, "Shock", Zone::Hand, db);
        scenario.with_library_top(P1, &["Island"]);
    });
    table.activate(brain.map(TargetRef::Object));
    table.runner.advance_until_stack_empty();
    let state = table.runner.state();
    let token = *state
        .battlefield
        .iter()
        .find(|id| state.objects[id].is_token)
        .unwrap();
    assert_eq!(state.objects[&token].name, "The Stone Brain");

    activate(&mut table.runner, token, FACE);
    assert!(!table.runner.state().objects.contains_key(&token));
    table.runner.resolve_top();
    answer_name(&mut table.runner, BOLT);
    let found = bolt.unwrap();
    assert!(
        matches!(&table.runner.state().waiting_for,
            WaitingFor::SearchChoice { player: P0, cards, .. } if cards == &[found]),
        "{:?}",
        table.runner.state().waiting_for
    );
    table
        .runner
        .act(GameAction::SelectCards { cards: vec![found] })
        .unwrap();
    settled(&table.runner);
    assert_eq!(table.runner.state().objects[&found].zone, Zone::Exile);
}
