//! Latest pose per entity in a contiguous, not-yet-sequenced run of state.
//! The DLL applies SetPhysInfo as a full array of absolute transforms. An
//! absent body means "leave it alone", so a partial array is never replaceable.
use rustc_hash::FxHashMap;
use shared::des::{EntityUpdate as U, Lid};
use std::mem::discriminant;

pub(super) fn class(updates: &[U]) -> Option<&'static str> {
    if !matches!(updates.first(), Some(U::CurrentEntity(_))) {
        return None;
    }
    let mut tag = "entity_kinematic";
    for u in updates {
        match u {
            U::CurrentEntity(_) => {}
            U::SetPosition(x, y) | U::SetVelocity(x, y) if x.is_finite() && y.is_finite() => {}
            U::SetRotation(a) | U::SetWandRotation(a) | U::SetAiRotation(a) if a.is_finite() => {}
            U::SetPhysInfo(v)
                if !v.is_empty()
                    && v.iter().all(|body| {
                        body.is_some_and(|p| {
                            [p.x, p.y, p.angle, p.vx, p.vy, p.av]
                                .into_iter()
                                .all(f32::is_finite)
                        })
                    }) =>
            {
                tag = "entity_pose"
            }
            _ => return None,
        }
    }
    Some(tag)
}

pub(super) fn merge(a: Vec<U>, b: Vec<U>) -> Option<Vec<U>> {
    if a.len() + b.len() > 4096 {
        return None;
    }
    // Validate each packet separately. A malformed second packet must never
    // inherit the first one's final LID, even for an otherwise valid field.
    class(&a)?;
    class(&b)?;
    let mut rows: Vec<(Lid, Vec<U>)> = Vec::new();
    let mut indexes = FxHashMap::default();
    let mut current = None;
    for u in a.into_iter().chain(b) {
        if let U::CurrentEntity(lid) = u {
            current = Some(lid);
            continue;
        }
        let lid = current?;
        let i = *indexes.entry(lid).or_insert_with(|| {
            rows.push((lid, Vec::new()));
            rows.len() - 1
        });
        let fields = &mut rows[i].1;
        if let Some(old) = fields
            .iter_mut()
            .find(|old| discriminant(*old) == discriminant(&u))
        {
            if let (U::SetPhysInfo(left), U::SetPhysInfo(right)) = (&*old, &u)
                && left.len() != right.len()
            {
                return None;
            }
            *old = u;
        } else {
            fields.push(u);
        }
    }
    let mut result = Vec::new();
    for (lid, fields) in rows {
        result.push(U::CurrentEntity(lid));
        result.extend(fields);
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{flow::SendBacklog, messages::NetMsg, protocol};
    use shared::{
        RemoteMessage,
        des::{PhysBodyInfo, RemoteDes},
    };
    use std::time::Instant;

    fn point(n: f32) -> Option<PhysBodyInfo> {
        Some(PhysBodyInfo {
            x: n,
            y: n + 1.,
            angle: -n,
            vx: n - 1.,
            vy: 3.,
            av: 0.1,
        })
    }

    fn patch(lid: u32, n: f32) -> Vec<U> {
        vec![
            U::CurrentEntity(Lid(lid)),
            U::SetPhysInfo(vec![point(n), point(-n)]),
        ]
    }

    fn message(items: Vec<U>) -> NetMsg {
        NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(items)))
    }

    #[test]
    fn absorbed_projectile_has_a_distinct_terminal_record_after_max_hp() {
        use shared::des::Gid;
        let end = U::ConsumeProjectile {
            lid: Lid(8),
            gid: Gid(u64::MAX - 1),
        };
        assert_eq!(bitcode::encode(&U::RemoveEntity(Lid(8)))[0], 6);
        assert_eq!(bitcode::encode(&U::SetMaxHp(None))[0], 23);
        assert_eq!(bitcode::encode(&end)[0], 24);
        let wire = protocol::encode(&message(vec![U::RemoveEntity(Lid(7)), end]));
        let NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(items))) =
            protocol::decode(&wire).unwrap()
        else {
            panic!("Expected an ordered DES update");
        };
        assert!(matches!(
            items.as_slice(),
            [U::RemoveEntity(Lid(7)), U::ConsumeProjectile { lid: Lid(8), gid }]
                if *gid == Gid(u64::MAX - 1)
        ));
    }

    #[test]
    fn only_complete_same_topology_can_replace_absolute_transforms() {
        let a = patch(8, 1.);
        assert_eq!(class(&a), Some("entity_pose"));
        let mut b = patch(8, 2.);
        b.extend(patch(18, 3.));
        let c = merge(a.clone(), b).unwrap();
        assert_eq!(c.len(), 4);
        assert!(matches!(&c[0], U::CurrentEntity(Lid(8))));
        assert!(matches!(&c[1],U::SetPhysInfo(v) if *v==[point(2.),point(-2.)]));
        assert!(matches!(&c[3],U::SetPhysInfo(v) if *v==[point(3.),point(-3.)]));
        for item in [
            U::SetPhysInfo(vec![None, point(1.)]),
            U::SetPhysInfo(vec![]),
            U::SetPhysInfo(vec![point(f32::NAN), point(1.)]),
            U::SetHp(1.),
            U::SetMaxHp(None),
            U::SetCost(1),
            U::SetIsEnabled(true),
            U::SetAnimations(vec![]),
            U::SetWand(None),
            U::SetGameEffects(vec![]),
            U::RemoveEntity(Lid(8)),
            U::ConsumeProjectile {
                lid: Lid(8),
                gid: shared::des::Gid(16),
            },
        ] {
            let b = vec![U::CurrentEntity(Lid(8)), item];
            assert_eq!(class(&b), None);
            assert!(merge(a.clone(), b.clone()).is_none());
            assert!(merge(b, a.clone()).is_none());
        }
        let resized = vec![U::CurrentEntity(Lid(8)), U::SetPhysInfo(vec![point(1.)])];
        assert!(merge(a.clone(), resized).is_none());
        assert!(merge(a.clone(), vec![U::SetRotation(1.)]).is_none());
        assert!(
            merge(
                a,
                vec![U::CurrentEntity(Lid(8)), U::SetRotation(f32::INFINITY)]
            )
            .is_none()
        );
    }

    #[test]
    fn checkpoints_and_poses_refresh_their_own_receiver_without_crossing_events() {
        use shared::{
            WorldPos,
            des::{DesToProxy, Gid, UpdateOrUpload, UpdatePosition},
        };
        let now = Instant::now();
        let checkpoint = |x: i32| {
            NetMsg::ForwardDesToProxy(DesToProxy::UpdatePosition(UpdateOrUpload::Update(
                UpdatePosition {
                    gid: Gid(84),
                    pos: WorldPos { x, y: 0 },
                    counter: 1,
                    is_charmed: false,
                    hp: 3.0,
                    max_hp: None,
                    phys: vec![],
                    synced_var: vec![],
                },
            )))
        };
        let push = |q: &mut SendBacklog, m: NetMsg| {
            assert!(q.enqueue(protocol::encode(&m), m.traffic_kind(), now))
        };
        for first_pose in [true, false] {
            let mut queue = SendBacklog::empty(now);
            for n in 1..=600 {
                let pose = message(patch(2, n as f32));
                if first_pose {
                    push(&mut queue, pose);
                    push(&mut queue, checkpoint(n));
                } else {
                    push(&mut queue, checkpoint(n));
                    push(&mut queue, pose);
                }
            }
            assert_eq!(queue.len(), 2);
            assert_eq!(queue.merged_count(), 1198);
            let NetMsg::ForwardDesToProxy(DesToProxy::UpdatePositions(v)) =
                protocol::decode(&queue.items[usize::from(first_pose)].data).unwrap()
            else {
                panic!()
            };
            assert!(
                matches!(v.as_slice(),[UpdateOrUpload::Update(p)] if p.gid==Gid(84) && p.pos.x==600)
            );
            let NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(v))) =
                protocol::decode(&queue.items[usize::from(!first_pose)].data).unwrap()
            else {
                panic!()
            };
            assert!(matches!(&v[1],U::SetPhysInfo(v) if *v==[point(600.),point(-600.)]));
            for event in [
                NetMsg::ModRaw { data: vec![11] },
                message(vec![U::CurrentEntity(Lid(2)), U::SetHp(1.)]),
                NetMsg::ForwardDesToProxy(DesToProxy::RequestAuthority {
                    pos: WorldPos { x: 30, y: 0 },
                }),
            ] {
                let before = queue.len();
                push(&mut queue, event);
                push(&mut queue, checkpoint(640));
                push(&mut queue, message(patch(2, 640.)));
                assert_eq!(queue.len(), before + 3);
            }
            push(&mut queue, NetMsg::MapData(FxHashMap::default()));
            let before = queue.len();
            push(&mut queue, checkpoint(660));
            push(&mut queue, message(patch(2, 660.)));
            assert_eq!(queue.len(), before + 1);
        }
    }

    #[test]
    fn pending_physics_cannot_cross_other_messages() {
        let now = Instant::now();
        let mut queue = SendBacklog::empty(now);
        let push = |q: &mut SendBacklog, m: NetMsg| {
            assert!(q.enqueue(protocol::encode(&m), m.traffic_kind(), now))
        };
        for n in 1..=600 {
            let packet = message(if n % 2 == 0 {
                patch(2, n as f32)
            } else {
                vec![U::CurrentEntity(Lid(2)), U::SetVelocity(n as f32, 0.)]
            });
            push(&mut queue, packet);
        }
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.merged_count(), 599);
        let front = queue.items.front().unwrap();
        assert_eq!(front.kind, "entity_pose");
        let NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(items))) =
            protocol::decode(&front.data).unwrap()
        else {
            panic!()
        };
        assert!(matches!(items[1], U::SetVelocity(599., 0.)));
        assert!(matches!(&items[2],U::SetPhysInfo(v) if *v==[point(600.),point(-600.)]));
        push(&mut queue, NetMsg::MapData(FxHashMap::default()));
        push(&mut queue, message(patch(2, 601.)));
        push(
            &mut queue,
            message(vec![U::CurrentEntity(Lid(2)), U::SetHp(0.)]),
        );
        push(&mut queue, message(patch(2, 602.)));
        assert_eq!(queue.len(), 5);
        assert_eq!(queue.merged_count(), 599);
    }
}
