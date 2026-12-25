mod common;
use common::*;
use orr_ecs::{ComponentRegistryBuilder, Frame, FrameDecodeError};

/// Builds a frame that exercises every serialized part: despawned slots with
/// bumped versions and a non-empty free list, sparse component sets, a set
/// singleton, freed and live `FrameList`s, and a non-zero tick.
fn build_frame() -> Frame {
    let mut f = Frame::new(test_registry());
    let mut es = Vec::new();
    for i in 0..200i64 {
        let e = f.spawn();
        f.add(e, Pos { x: i, y: -i });
        if i % 2 == 0 {
            f.add(e, Vel { x: i * 3, y: 1 });
        }
        if i % 5 == 0 {
            f.add(e, Health { hp: i as i32, max: 100 });
        }
        if i % 7 == 0 {
            f.add(e, Tag { value: i as u32 });
        }
        es.push(e);
    }
    for i in (0..200).step_by(3) {
        f.despawn(es[i]);
    }
    for i in 0..10 {
        let e = f.spawn();
        f.add(e, Pos { x: 1000 + i, y: 0 });
    }
    f.set_singleton(GameConfig { gravity: -981, max_players: 4 });
    let keep = f.alloc_list::<Score>();
    let gone = f.alloc_list::<Score>();
    let other = f.alloc_list::<Score>();
    for v in 0..5 {
        f.list_push(keep, Score { value: v });
        f.list_push(gone, Score { value: v * 10 });
    }
    f.list_push(other, Score { value: 77 });
    f.list_free(gone);
    f.set_tick(42);
    f
}

/// One deterministic mutation round touching every structure.
fn step(f: &mut Frame, i: i64) {
    let mut es = Vec::new();
    f.query::<(&Pos,)>().for_each(|e, _| es.push(e));
    f.query::<(&mut Pos, &Vel)>().for_each(|_, (p, v)| {
        p.x += v.x;
        p.y += v.y;
    });
    for (n, &e) in es.iter().enumerate() {
        match (n as i64 + i) % 6 {
            0 => {
                f.despawn(e);
            }
            1 => {
                f.add(e, Vel { x: i, y: n as i64 });
            }
            2 => {
                f.remove::<Vel>(e);
            }
            _ => {}
        }
    }
    let e = f.spawn();
    f.add(e, Pos { x: i, y: i });
    let l = f.alloc_list::<Score>();
    f.list_push(l, Score { value: i });
    f.singleton_mut::<GameConfig>().gravity += i;
    f.set_tick(f.tick() + 1);
}

#[test]
fn round_trip_keeps_checksum_and_bytes() {
    let f = build_frame();
    let bytes = f.to_bytes();
    let g = Frame::from_bytes(test_registry(), &bytes).expect("decode");
    assert_eq!(g.checksum(), f.checksum());
    assert_eq!(g.tick(), 42);
    assert_eq!(g.alive_count(), f.alive_count());
    assert_eq!(g.singleton::<GameConfig>(), f.singleton::<GameConfig>());
    assert_eq!(g.to_bytes(), bytes, "re-serializing the restored frame must reproduce the bytes");
}

#[test]
fn restored_frame_continues_identically() {
    let mut a = build_frame();
    let mut b = Frame::from_bytes(test_registry(), &a.to_bytes()).unwrap();
    for i in 0..60 {
        step(&mut a, i);
        step(&mut b, i);
        assert_eq!(a.checksum(), b.checksum(), "diverged at step {i}");
    }
}

#[test]
fn empty_frame_round_trips() {
    let f = Frame::new(test_registry());
    let g = Frame::from_bytes(test_registry(), &f.to_bytes()).unwrap();
    assert_eq!(g.checksum(), f.checksum());
}

#[test]
fn identical_frames_serialize_identically() {
    // Separate registries and separate build runs.
    assert_eq!(build_frame().to_bytes(), build_frame().to_bytes());
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = build_frame().to_bytes();
    for len in 0..bytes.len() {
        assert!(Frame::from_bytes(test_registry(), &bytes[..len]).is_err(), "prefix of {len} bytes decoded");
    }
}

#[test]
fn every_single_byte_corruption_is_an_error() {
    let bytes = build_frame().to_bytes();
    for i in 0..bytes.len() {
        let mut bad = bytes.clone();
        bad[i] ^= 0x5a;
        assert!(Frame::from_bytes(test_registry(), &bad).is_err(), "flipping byte {i} decoded");
    }
}

#[test]
fn header_and_trailer_errors() {
    let bytes = build_frame().to_bytes();

    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert_eq!(Frame::from_bytes(test_registry(), &bad).err(), Some(FrameDecodeError::BadMagic));

    let mut bad = bytes.clone();
    bad[4..8].copy_from_slice(&99u32.to_le_bytes());
    assert_eq!(Frame::from_bytes(test_registry(), &bad).err(), Some(FrameDecodeError::UnsupportedVersion(99)));

    let mut bad = bytes.clone();
    bad.push(0);
    assert_eq!(Frame::from_bytes(test_registry(), &bad).err(), Some(FrameDecodeError::TrailingBytes));

    assert!(matches!(Frame::from_bytes(test_registry(), &[]), Err(FrameDecodeError::Truncated)));
}

#[test]
fn mismatched_registry_is_rejected() {
    let bytes = build_frame().to_bytes();

    // Same types, different registration order.
    let mut b = ComponentRegistryBuilder::new();
    b.register_component::<Vel>("Vel");
    b.register_component::<Pos>("Pos");
    b.register_component::<Health>("Health");
    b.register_component::<Tag>("Tag");
    b.register_singleton::<GameConfig>("GameConfig");
    b.register_list::<Score>("Score");
    assert!(matches!(
        Frame::from_bytes(b.build(), &bytes),
        Err(FrameDecodeError::SchemaEntry { kind: "component", index: 0 })
    ));

    // Fewer types.
    let empty = ComponentRegistryBuilder::new().build();
    assert!(matches!(
        Frame::from_bytes(empty, &bytes),
        Err(FrameDecodeError::SchemaCount { kind: "component", expected: 0, found: 4 })
    ));
}

#[test]
fn forged_huge_count_does_not_allocate_or_panic() {
    // Empty registry layout: magic, version, tick, three zero counts, then
    // the allocator's `alive_count` and slot count (at byte 32).
    let empty = ComponentRegistryBuilder::new().build();
    let mut bytes = Frame::new(empty.clone()).to_bytes();
    bytes[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(Frame::from_bytes(empty, &bytes).err(), Some(FrameDecodeError::Truncated));
}

#[test]
fn deterministic_garbage_never_panics() {
    // xorshift; test-side only, not sim code.
    let mut s = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..500 {
        let len = {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % 200) as usize
        };
        let junk: Vec<u8> = (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                s as u8
            })
            .collect();
        assert!(Frame::from_bytes(test_registry(), &junk).is_err());
    }
}

/// Same names in another order, one type with another size, one type gone and one new.
#[test]
fn carried_to_keeps_entities_and_every_store_with_the_same_name_and_size() {
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
    struct BigHealth([i64; 3]);
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
    struct Place([i64; 2]); // another Rust type for "Pos"

    let old = build_frame();
    let before = old.checksum();
    let same = old.carried_to(test_registry());
    assert_eq!(same.to_bytes(), old.to_bytes(), "the same layout carries everything");

    let mut b = ComponentRegistryBuilder::new();
    b.register_component::<BigHealth>("Health");
    b.register_component::<Vel>("Vel");
    b.register_component::<Tag>("Renamed");
    b.register_component::<Place>("Pos");
    b.register_singleton::<GameConfig>("GameConfig");
    b.register_list::<Score>("Score");
    let mut new = old.carried_to(b.build());
    assert_eq!((new.tick(), old.checksum()), (42, before));
    assert!(new.entities().eq(old.entities()));
    let (entities, places) = new.dense::<Place>();
    let (old_entities, positions) = old.dense::<Pos>();
    assert_eq!(entities, old_entities);
    assert!(places.iter().zip(positions).all(|(a, b)| a.0 == [b.x, b.y]));
    assert_eq!(new.dense::<Vel>(), old.dense::<Vel>());
    assert_eq!((new.count::<BigHealth>(), new.count::<Tag>()), (0, 0), "another size or name is not carried");
    assert_eq!(new.singleton::<GameConfig>(), old.singleton::<GameConfig>());
    // The free lists came along: the next entity and list handles are the ones of the old frame.
    let mut old = old;
    assert_eq!(new.spawn(), old.spawn());
    assert_eq!(new.alloc_list::<Score>(), old.alloc_list::<Score>());
}

/// Every kind of store with another size: named until the conversion fills it in.
#[test]
fn lost_in_names_what_changed_its_size_and_came_out_empty() {
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
    struct Big([i64; 9]);
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
    struct BigConfig([i64; 9]);
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
    struct BigScore([i64; 9]);

    let old = build_frame();
    assert!(old.lost_in(&old.carried_to(test_registry())).is_empty(), "the same layout loses nothing");

    let mut b = ComponentRegistryBuilder::new();
    b.register_component::<Vel>("Vel");
    b.register_component::<Tag>("Renamed");
    b.register_component::<Big>("Health");
    b.register_singleton::<BigConfig>("GameConfig");
    b.register_list::<BigScore>("Score");
    let registry = b.build();
    let forgot = old.carried_to(registry.clone());
    assert_eq!(old.lost_in(&forgot), ["component \"Health\"", "singleton \"GameConfig\"", "list \"Score\""]);

    let mut filled = old.carried_to(registry.clone());
    let owner = old.dense::<Health>().0[0];
    filled.add(owner, Big([0; 9]));
    filled.set_singleton(BigConfig([1; 9]));
    let list = filled.alloc_list::<BigScore>();
    filled.list_push(list, BigScore([0; 9]));
    assert!(old.lost_in(&filled).is_empty(), "one entity is enough: a conversion may drop some");

    // Nothing to lose: the entities are gone, or the old frame held nothing.
    let mut gone = forgot;
    for &entity in old.dense::<Health>().0 {
        gone.despawn(entity);
    }
    assert!(!old.lost_in(&gone).iter().any(|what| what.contains("Health")));
    let empty = Frame::new(test_registry());
    assert!(empty.lost_in(&empty.carried_to(registry)).is_empty());
}
