use super::*;
use world_model::encoding::PixelRunner;

// The real density table is supplied separately. Deliberately use IDs
// different from the ones on the QA computer.
const MOSS: Pixel = Pixel {
    material: 1,
    flags: PixelFlags::Normal,
};
const SNOW: Pixel = Pixel {
    material: 2,
    flags: PixelFlags::Normal,
};
const AT: usize = CELL + 13;

fn names() -> String {
    format!("3:air4:moss4:snow{}11:rock_static", "1:x".repeat(19))
}

fn terrain_with_growth(growth: Pixel, support: Pixel) -> NoitaWorldUpdate {
    let mut runs = PixelRunner::new();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        let p = match i {
            AT => growth,
            i if i == AT + 4 => ROCK,
            i if i == AT + 8 => SNOW,
            i if i == AT + CHUNK_SIZE => support,
            CELL => AIR,
            i if i == CELL + 1 => ROCK,
            _ if (21..32).contains(&(i / CHUNK_SIZE)) && i % CHUNK_SIZE < 24 => ROCK,
            _ => AIR,
        };
        runs.put_pixel(p.to_raw());
    }
    runs.into_noita_update(128, -128, 127, 127)
}

fn apply(w: &mut WorldManager, update: &NoitaWorldUpdate) {
    w.read_area(&update.save());
    w.add_end(0, &[1, -1, 1, -1, 0, 0]);
}

fn rock_face(w: &mut WorldManager) {
    setup(w, AIR, AIR);
    for id in [1, 2] {
        w.materials
            .insert(id, (1, 1, CellType::Liquid(LiquidType::Sand), 0));
    }
    w.material_order(names().as_bytes());
    sample(w, Instant::now());
}

#[test]
fn isolated_new_moss_requires_the_original_owner_and_preserves_snow_and_a_fresh_block() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    apply(&mut w, &terrain_with_growth(MOSS, ROCK));
    let now = Instant::now();
    let ticket = request(&mut w, now);
    let response = now + TICK * 4;
    w.confirm_terrain(EDGE, STRANGER, ticket, digest(&w), response);
    sample(&mut w, response);
    assert!(writes(&mut w).is_empty());
    w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
    assert!(writes(&mut w).is_empty());
    sample(&mut w, response);
    assert_eq!(writes(&mut w), [(AT, AIR)]);
    no_retry(&mut w, response + COOLDOWN);
}

#[test]
fn never_infer_a_surface_type_or_erase_an_existing_patch() {
    for case in 0..14 {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        let mut growth = MOSS;
        let mut support = ROCK;
        match case {
            0 => growth = SNOW,
            1 => growth = ROCK,
            2 => growth = WATER,
            3 => growth.flags = PixelFlags::Fluid,
            4 => support = SNOW,
            5 => support = WATER,
            6 => {
                w.materials
                    .insert(1, (1, 1, CellType::Liquid(LiquidType::Static), 0));
            }
            7 => {
                w.materials.remove(&22);
            }
            8 => w.material_order(b"3:air4:moss11:rock_stat"),
            9 => w.track_body(141, -108, Instant::now()),
            10 => {
                w.allow_terrain_checks(false);
                w.allow_terrain_checks(true);
            }
            11 => w.material_order((names() + "4:moss").as_bytes()),
            12 => w.material_order((names() + "3:air").as_bytes()),
            13 => {
                w.checks.views.clear();
            }
            _ => unreachable!(),
        }
        apply(&mut w, &terrain_with_growth(growth, support));
        no_retry(&mut w, Instant::now());
    }
}

#[test]
fn fresh_edit_or_approaching_the_ground_while_waiting_cancels_the_repair() {
    for case in 0..4 {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        apply(&mut w, &terrain_with_growth(MOSS, ROCK));
        let now = Instant::now();
        let ticket = request(&mut w, now);
        let response = now + TICK * 4;
        w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
        match case {
            0 => apply(&mut w, &terrain_with_growth(ROCK, ROCK)),
            1 => apply(&mut w, &terrain_with_growth(SNOW, ROCK)),
            2 => w.material_order(b"bad"),
            3 => {
                w.track_body(141, -108, response);
                w.terrain_sampled(EDGE, 0, response);
            }
            _ => unreachable!(),
        }
        sample(&mut w, response);
        assert!(writes(&mut w).is_empty(), "case {case}");
    }
}

#[test]
fn no_growth_claim_after_reattach_owner_change_missing_sample_or_duplicate_rectangle() {
    for case in 0..7 {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        let update = terrain_with_growth(MOSS, ROCK);
        if case == 0 {
            w.read_area(&update.save());
        }
        apply(&mut w, &update);
        let mut now = Instant::now();
        match case {
            0 => {}
            1 => {
                w.material_order(&[]);
                w.material_order(names().as_bytes());
            }
            2 => {
                w.checks.disconnected(HOST);
            }
            3 => {
                w.clear_sampling();
            }
            4 => now += Duration::from_secs(3),
            5 => {
                w.materials
                    .insert(22, (1, 1, CellType::Liquid(LiquidType::Sand), 0));
            }
            6 => {
                w.chunk_state.insert(
                    EDGE,
                    ChunkState::Listening {
                        authority: STRANGER,
                        priority: 0,
                    },
                );
            }
            _ => unreachable!(),
        }
        no_retry(&mut w, now);
    }
}

#[test]
fn moss_parser_counts_utf8_bytes_and_rejects_reassigned_air_and_ambiguous_names() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    let valid = names().replacen("1:x", "2:а", 1);
    w.material_order(valid.as_bytes());
    assert!(w.surface_types().is_some());
    for bad in [
        "3:air4:moss",
        "3:gas4:moss11:rock_static",
        "3:air+4:moss11:rock_static",
        "4:moss3:air11:rock_static",
        &(valid.clone() + "0:"),
        &(valid.clone() + "11:rock_static"),
        &(valid.clone() + "4000:abc"),
        &(valid.clone() + &"1:x".repeat(2050)),
    ] {
        w.material_order(bad.as_bytes());
        assert!(w.surface_types().is_none());
    }
}

#[test]
fn sparse_new_moss_does_not_authorize_an_existing_growth_or_any_other_pixel() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    let mut snapshot = WorldModel::default();
    let update = terrain_with_growth(MOSS, ROCK);
    snapshot.apply_noita_update(&update, &mut Default::default());
    w.outbound_model
        .apply_chunk_data(EDGE, &snapshot.get_chunk_data(EDGE).unwrap());
    w.outbound_model.reset_change_tracking();
    apply(&mut w, &update);
    no_retry(&mut w, Instant::now());
}

fn owner_sprout(w: &mut WorldManager) {
    w.owner_delta(
        HOST,
        &ChunkDelta::sparse_fixture(EDGE, AT, MOSS.material),
        0,
    );
    assert_eq!(writes(w), [(AT, MOSS)]);
}

#[test]
fn the_guest_can_lose_owner_moss_after_replaying_a_shot() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    owner_sprout(&mut w);
    apply(&mut w, &terrain_with_growth(MOSS, ROCK));
    apply(&mut w, &terrain_with_growth(AIR, ROCK));
    let now = Instant::now();
    let ticket = request(&mut w, now);
    let response = now + TICK * 4;
    w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
    sample(&mut w, response);
    assert_eq!(writes(&mut w), [(AT, MOSS)]);
    for step in 0..8 {
        sample(&mut w, response + TICK * step);
        assert!(writes(&mut w).is_empty() && w.get_emitted_msgs().is_empty());
    }
}

#[test]
fn do_not_fill_an_occupied_cell_or_unsupported_powder_or_replace_a_player() {
    for case in 0..6 {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        owner_sprout(&mut w);
        let mut growth = AIR;
        let mut support = ROCK;
        match case {
            0 => growth = SNOW,
            1 => growth = ROCK,
            2 => growth = WATER,
            3 => support = WATER,
            4 => w.material_order(&[]),
            5 => w.track_body(141, -108, Instant::now()),
            _ => unreachable!(),
        }
        apply(&mut w, &terrain_with_growth(growth, support));
        let now = Instant::now();
        if case == 5 {
            for step in 0..8 {
                let t = now + TICK * step;
                w.track_body(141, -108, t);
                w.terrain_sampled(EDGE, 0, t);
                assert!(writes(&mut w).is_empty() && w.get_emitted_msgs().is_empty());
            }
        } else {
            no_retry(&mut w, now);
        }
    }
}

#[test]
fn rejected_or_timed_out_growth_probe_never_delays_a_new_stone_repair() {
    for timed_out in [false, true] {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        apply(&mut w, &terrain_with_growth(MOSS, ROCK));
        let now = Instant::now();
        let ticket = request(&mut w, now);
        let mut response = now + TICK * 4;
        if timed_out {
            response += MAX_WAIT;
            w.checks.poll(&mut sampling::Resample::default(), response);
        } else {
            let mut wrong = digest(&w);
            wrong[0] ^= 1;
            w.confirm_terrain(EDGE, HOST, ticket, wrong, response);
        }
        no_retry(&mut w, response);
        let after = response + TICK * 7;
        w.outbound_model.apply_chunk_data(EDGE, &grid(AIR, AIR));
        let next = request(&mut w, after);
        assert!(next > ticket);
        w.confirm_terrain(EDGE, HOST, next, digest(&w), after + TICK * 4);
        sample(&mut w, after + TICK * 4);
        assert_eq!(writes(&mut w), [(CELL + 1, ROCK)]);
    }
}

const SLEEPING: Pixel = Pixel {
    flags: PixelFlags::Fluid,
    ..MOSS
};

// x=120, y=-114 on the real torn edge. There is air directly below
// the sprout and the rock is on the left, above a second cavity.
fn lip(w: &mut WorldManager, wall: Pixel) -> impl Fn(Pixel) -> NoitaWorldUpdate + use<> {
    rock_face(w);
    let shape = move |growth| {
        let mut data = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            data.set_pixel(
                i,
                if i == AT {
                    growth
                } else if i == AT - 1 {
                    wall
                } else {
                    AIR
                },
            );
        }
        data
    };
    let initial = shape(AIR).to_chunk_data();
    w.inbound_model.apply_chunk_data(EDGE, &initial);
    w.outbound_model.apply_chunk_data(EDGE, &initial);
    w.inbound_model.reset_change_tracking();
    w.outbound_model.reset_change_tracking();
    sample(w, Instant::now());
    move |growth| {
        let mut runs = PixelRunner::new();
        let data = shape(growth);
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            runs.put_pixel(data.pixel(i).to_raw());
        }
        runs.into_noita_update(128, -128, 127, 127)
    }
}

#[test]
fn single_sprout_on_a_shared_stone_lip_survives_its_own_sleep_flag_changes() {
    let (_dir, mut w) = fixture(false);
    let update = lip(&mut w, ROCK);
    for p in [SLEEPING, MOSS, SLEEPING, MOSS, SLEEPING] {
        apply(&mut w, &update(p));
    }
    let now = Instant::now();
    let ticket = request(&mut w, now);
    let response = now + TICK * 4;
    w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
    sample(&mut w, response);
    assert_eq!(writes(&mut w), [(AT, AIR)]);
}

#[test]
fn unsupported_growth_and_initial_static_and_other_powders_on_a_wall_are_never_claimed() {
    for case in 0..6 {
        let (_dir, mut w) = fixture(false);
        let update = lip(
            &mut w,
            match case {
                0 => AIR,
                1 => SNOW,
                2 => WATER,
                _ => ROCK,
            },
        );
        if case == 3 {
            apply(&mut w, &update(SLEEPING));
        } else if case == 4 {
            apply(&mut w, &update(SNOW));
            apply(&mut w, &update(MOSS));
        } else {
            apply(&mut w, &update(MOSS));
            if case == 5 {
                apply(&mut w, &update(SNOW));
                apply(&mut w, &update(MOSS));
            }
        }
        no_retry(&mut w, Instant::now());
    }
}

#[test]
fn a_new_sprout_in_an_observed_stone_gap_does_not_hide_the_missing_pixel() {
    for sprout in [MOSS, SLEEPING] {
        let (_dir, mut w) = fixture(false);
        rock_face(&mut w);
        let mut restored = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            restored.set_pixel(
                i,
                if i == CELL + 1
                    || i == AT
                    || ((21..32).contains(&(i / CHUNK_SIZE)) && i % CHUNK_SIZE < 24)
                {
                    ROCK
                } else {
                    AIR
                },
            );
        }
        let terrain = restored.to_chunk_data();
        w.inbound_model.apply_chunk_data(EDGE, &terrain);
        w.outbound_model.apply_chunk_data(EDGE, &terrain);
        w.inbound_model.reset_change_tracking();
        w.outbound_model.reset_change_tracking();
        sample(&mut w, Instant::now());
        apply(&mut w, &terrain_with_growth(AIR, ROCK));
        apply(&mut w, &terrain_with_growth(sprout, ROCK));
        let now = Instant::now();
        let ticket = request(&mut w, now);
        let response = now + TICK * 4;
        w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
        sample(&mut w, response);
        assert_eq!(writes(&mut w), [(AT, ROCK)]);
    }
}

#[test]
fn no_wall_anchor_across_a_row_or_across_a_change_of_support() {
    let (_dir, mut w) = fixture(false);
    let update = lip(&mut w, ROCK);
    let types = w.surface_types().unwrap();
    let mut lane = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        lane.set_pixel(i, AIR);
    }
    let right = CHUNK_SIZE * 5 - 1;
    lane.set_pixel(right, ROCK);
    assert_eq!(types.anchor(right + 1, &lane, &lane), None);
    lane.set_pixel(right, AIR);
    lane.set_pixel(right + 1, ROCK);
    assert_eq!(types.anchor(right, &lane, &lane), None);

    apply(&mut w, &update(MOSS));
    let now = Instant::now();
    let ticket = request(&mut w, now);
    let response = now + TICK * 4;
    w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
    // The local anchor is removed and replaced before the next full read.
    let mut change = PixelRunner::new();
    change.put_pixel(SNOW.to_raw());
    let x = 128 + ((AT - 1) % CHUNK_SIZE) as i32;
    let y = -128 + (AT / CHUNK_SIZE) as i32;
    w.read_area(&change.into_noita_update(x, y, 0, 0).save());
    w.read_area(&update(MOSS).save());
    w.add_end(0, &[1, -1, 1, -1, 0, 0]);
    no_retry(&mut w, response);
}

#[test]
fn sleeping_moss_requires_a_fresh_local_transition_with_the_same_lease() {
    for case in 0..3 {
        let (_dir, mut w) = fixture(false);
        let update = lip(&mut w, ROCK);
        apply(&mut w, &update(SLEEPING));
        match case {
            0 => w.checks.views.clear(),
            1 => {
                w.read_area(&update(MOSS).save());
                w.read_area(&update(SLEEPING).save());
                w.add_end(0, &[1, -1, 1, -1, 0, 0]);
            }
            2 => {
                // Initial local placement next to the player is exempt.
                w.checks.views.clear();
                w.track_body(141, -108, Instant::now());
                apply(&mut w, &update(AIR));
                apply(&mut w, &update(SLEEPING));
                w.track_body(227, -79, Instant::now());
            }
            _ => unreachable!(),
        }
        apply(&mut w, &update(MOSS));
        no_retry(&mut w, Instant::now());
    }
}

#[test]
fn an_unobserved_hole_is_not_inferred_from_owner_rock_against_a_local_sprout() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    let mut block = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        block.set_pixel(
            i,
            if i == AT {
                ROCK
            } else {
                w.outbound_model.chunk(EDGE).unwrap().pixel(i)
            },
        );
    }
    w.inbound_model
        .apply_chunk_data(EDGE, &block.to_chunk_data());
    w.inbound_model.reset_change_tracking();
    apply(&mut w, &terrain_with_growth(MOSS, ROCK));
    no_retry(&mut w, Instant::now());
}

#[test]
fn a_new_sprout_does_not_wait_twelve_seconds_after_the_wall_is_restored() {
    let (_dir, mut w) = fixture(false);
    rock_face(&mut w);
    apply(&mut w, &terrain_with_growth(MOSS, ROCK));
    let full = w.outbound_model.get_chunk_data(EDGE).unwrap();
    let mut missing = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        missing.set_pixel(
            i,
            if i == CELL + 1 {
                AIR
            } else {
                w.outbound_model.chunk(EDGE).unwrap().pixel(i)
            },
        );
    }
    let missing = missing.to_chunk_data();
    let now = Instant::now();
    w.outbound_model.apply_chunk_data(EDGE, &missing);
    w.outbound_model.reset_change_tracking();
    let solid = request(&mut w, now);
    let response = now + TICK * 4;
    w.confirm_terrain(EDGE, HOST, solid, digest(&w), response);
    sample(&mut w, response);
    assert_eq!(writes(&mut w), [(CELL + 1, ROCK)]);
    w.outbound_model.apply_chunk_data(EDGE, &full);
    w.outbound_model.reset_change_tracking();
    let growth = request(&mut w, response);
    w.confirm_terrain(EDGE, HOST, growth, digest(&w), response + TICK * 4);
    sample(&mut w, response + TICK * 4);
    assert_eq!(writes(&mut w), [(AT, AIR)]);
    // The second probe must not unlock an early repetition of the first.
    w.outbound_model.apply_chunk_data(EDGE, &missing);
    w.outbound_model.reset_change_tracking();
    no_retry(&mut w, response + TICK * 5);
}

#[test]
fn fresh_authoritative_lip_and_local_air_witness_allow_a_sprout_that_settled_between_reads() {
    for case in 0..5 {
        let (_dir, mut w) = fixture(false);
        let update = lip(&mut w, ROCK);
        // This time there was solid rock here in both games until the
        // owner's ordered delta. A snapshot of bare rock is insufficient.
        let mut original = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            original.set_pixel(i, if i == AT || i == AT - 1 { ROCK } else { AIR });
        }
        let block = original.to_chunk_data();
        w.inbound_model.apply_chunk_data(EDGE, &block);
        w.outbound_model.apply_chunk_data(EDGE, &block);
        w.inbound_model.reset_change_tracking();
        w.outbound_model.reset_change_tracking();
        sample(&mut w, Instant::now());
        cut(&mut w, false, HOST, AT);
        assert_eq!(writes(&mut w), [(AT, AIR)]);
        if case == 1 {
            // A partial sample cannot grant permission to overwrite.
            let mut r = PixelRunner::new();
            r.put_pixel(AIR.to_raw());
            w.read_area(&r.into_noita_update(141, -108, 0, 0).save());
            w.add_end(0, &[1, -1, 1, -1, 0, 0]);
        } else {
            apply(&mut w, &update(AIR));
        }
        if case == 2 {
            apply(&mut w, &update(SNOW));
            apply(&mut w, &update(AIR));
        }
        if case == 3 {
            w.checks.views.clear();
            sample(&mut w, Instant::now());
        }
        if case == 4 {
            w.track_body(141, -108, Instant::now());
            w.terrain_sampled(EDGE, 0, Instant::now());
            sample(&mut w, Instant::now());
        }
        apply(&mut w, &update(SLEEPING));
        let now = Instant::now();
        if case == 0 {
            let ticket = request(&mut w, now);
            let response = now + TICK * 4;
            w.confirm_terrain(EDGE, HOST, ticket, digest(&w), response);
            sample(&mut w, response);
            assert_eq!(writes(&mut w), [(AT, AIR)]);
        } else {
            no_retry(&mut w, now);
        }
    }
}
