// Run on a standalone Lua 5.1 shared library symlinked to lua51.dll in
// this crate's working directory; no Noita engine or active game required.
use noita_api::{EntityID, LuaComponent, PhysicsBodyID, lua::{LuaState, LUA, lua_bindings::lua_State}};
use std::ffi::{c_char,c_int};
#[test]
fn deleted_entities_and_missing_physics_do_not_mutate_or_leak_stack() {
    unsafe {
        let lib = libloading::Library::new("./lua51.dll").unwrap();
        let newstate = lib.get::<unsafe extern "C" fn()->*mut lua_State>(b"luaL_newstate\0").unwrap();
        let openlibs = lib.get::<unsafe extern "C" fn(*mut lua_State)>(b"luaL_openlibs\0").unwrap();
        let load = lib.get::<unsafe extern "C" fn(*mut lua_State,*const c_char)->c_int>(b"luaL_loadstring\0").unwrap();
        let raw = newstate(); openlibs(raw);
        let lua=LuaState::new(raw);lua.make_current();
        let script=c"adds=0; sets=0; gets=0; function EntityGetIsAlive(e) return e==1 end; function EntityAddComponent2(e,t) adds=adds+1; return 42 end; function EwextAddInitLuaComponent(e,t) adds=adds+1; return 43 end; function PhysicsBodyIDGetTransform(id) gets=gets+1; if id==7 then return 1,2,3,4,5,6 end; return nil end; function PhysicsBodyIDSetTransform(...) sets=sets+1 end; function fail() error('test') end; function counts() return adds,sets,gets end";
        assert_eq!(load(raw,script.as_ptr()),0); lua.call(0,0).unwrap();
        let base=LUA.lua_gettop(raw);
        assert!(EntityID::try_from(2isize).unwrap().add_component::<LuaComponent>().is_err());
        assert!(EntityID::try_from(2isize).unwrap().add_lua_init_component::<LuaComponent>("foo.lua").is_err());
        assert!(EntityID::try_from(1isize).unwrap().add_component::<LuaComponent>().is_ok());
        assert!(EntityID::try_from(1isize).unwrap().add_lua_init_component::<LuaComponent>("foo.lua").is_ok());
        for _ in 0..100 { assert!(PhysicsBodyID(0).get_transform().unwrap().is_none()); assert!(PhysicsBodyID(i32::MAX).get_transform().unwrap().is_none()); PhysicsBodyID(i32::MAX).set_transform(1.,2.,3.,4.,5.,6.).unwrap(); assert!(PhysicsBodyID(8).get_transform().unwrap().is_none()); PhysicsBodyID(8).set_transform(1.,2.,3.,4.,5.,6.).unwrap(); assert_eq!(LUA.lua_gettop(raw),base); }
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            for i in 0..6 {
                let mut values = [1.,2.,3.,4.,5.,6.];
                values[i] = bad;
                let [x,y,a,vx,vy,av] = values;
                PhysicsBodyID(7).set_transform(x,y,a,vx,vy,av).unwrap();
                assert_eq!(LUA.lua_gettop(raw),base);
            }
        }
        PhysicsBodyID(7).set_transform(1.,2.,3.,4.,5.,6.).unwrap();
        lua.get_global(c"fail"); assert!(lua.call(0,0).unwrap_err().to_string().contains("test")); assert_eq!(LUA.lua_gettop(raw),base);
        lua.get_global(c"counts");lua.call(0,3).unwrap();assert_eq!((lua.to_integer(-3),lua.to_integer(-2),lua.to_integer(-1)),(2,1,201)); lua.pop_last_n(3);
        // A's old entry must not survive a fresh handle obtained immediately
        // after forgetting B (for example after granting a shared pickup).
        use noita_api::{CachedTag, EntityManager};
        let script = c"tags='ew_client'; function EntityGetTags(e) return tags end; function EntityGetAllComponents(e) return {} end";
        assert_eq!(load(raw, script.as_ptr()), 0);
        lua.call(0, 0).unwrap();
        let a = EntityID::try_from(1isize).unwrap();
        let b = EntityID::try_from(2isize).unwrap();
        let mut manager = EntityManager::default();
        assert!(manager.handle(a).unwrap().has_tag(CachedTag::EwClient));
        manager.handle(b).unwrap().forget();
        assert_eq!(load(raw, c"tags=''".as_ptr()), 0);
        lua.call(0, 0).unwrap();
        let fresh = manager.handle(a).unwrap();
        assert!(!fresh.has_tag(CachedTag::EwClient));
        fresh.forget();
        manager.handle(b).unwrap();
        assert!(!manager.handle(a).unwrap().has_tag(CachedTag::EwClient));
        assert_eq!(LUA.lua_gettop(raw),base); LUA.lua_close(raw);
    }
}

// Exercise the public handles against the same comma-delimited membership
// test used by the original snapshot builder, including names with prefixes.
#[test]
fn fresh_snapshots_match_exact_tag_membership() {
    use noita_api::{CachedTag, ComponentTag, EntityManager, ItemComponent};
    const ENTITY: [&str; 11] = [
        "ew_client",
        "pitcheck_b",
        "seed_d",
        "boss_wizard",
        "card_action",
        "boss_centipede",
        "boss_centipede_active",
        "ew_des",
        "boss_dragon",
        "polymorphable_NOT",
        "egg_item",
    ];
    const COMPONENT: [&str; 9] = [
        "disabled_at_start",
        "sunbaby_sprite",
        "ew_synced_var",
        "disabled",
        "activate",
        "enabled_at_start",
        "shop_cost",
        "character",
        "ew_des_lua",
    ];
    fn subset(names: &[&str], mask: usize) -> String {
        names
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (mask & (1 << i) != 0).then_some(*s))
            .collect::<Vec<_>>()
            .join(",")
    }
    unsafe {
        let lib = libloading::Library::new("./lua51.dll").unwrap();
        let newstate = lib
            .get::<unsafe extern "C" fn() -> *mut lua_State>(b"luaL_newstate\0")
            .unwrap();
        let load = lib
            .get::<unsafe extern "C" fn(*mut lua_State, *const c_char) -> c_int>(
                b"luaL_loadstring\0",
            )
            .unwrap();
        let raw = newstate();
        assert!(!raw.is_null());
        let lua = LuaState::new(raw);
        lua.make_current();
        let script = c"
            function set_tags(e,c,on) entity_tags=e; component_tags=c; enabled=on end
            function EntityGetTags() return entity_tags end
            function EntityGetAllComponents() return {42} end
            function ComponentGetTypeName() return 'ItemComponent' end
            function ComponentGetIsEnabled() return enabled end
            function ComponentGetTags() return component_tags end
        ";
        assert_eq!(load(raw, script.as_ptr()), 0);
        lua.call(0, 0).unwrap();
        let base = LUA.lua_gettop(raw);
        let entity = EntityID::try_from(1isize).unwrap();
        let mut manager = EntityManager::default();
        let mut check = |e: &str, c: &str, enabled| {
            lua.get_global(c"set_tags");
            lua.push_string(e);
            lua.push_string(c);
            lua.push_bool(enabled);
            lua.call(3, 0).unwrap();
            manager.set_bypass_cache(false);
            let handle = manager.handle(entity).unwrap();
            for tag in ENTITY {
                let present = format!(",{e},").contains(&format!(",{tag},"));
                assert_eq!(
                    handle.has_tag(CachedTag::from_tag(tag)),
                    present,
                    "{tag} in {e:?}"
                );
            }
            for name in COMPONENT {
                let present = format!(",{c},").contains(&format!(",{name},"));
                let tag = ComponentTag::from_str(name);
                assert_eq!(
                    handle
                        .try_get_first_component_including_disabled::<ItemComponent>(tag)
                        .is_some(),
                    present,
                    "{name} in {c:?}"
                );
                assert_eq!(
                    handle
                        .try_get_first_component::<ItemComponent>(tag)
                        .is_some(),
                    enabled && present,
                    "{name} in {c:?}"
                );
            }
            assert!(
                handle
                    .try_get_first_component_including_disabled::<ItemComponent>(ComponentTag::None)
                    .is_some()
            );
            assert_eq!(LUA.lua_gettop(raw), base);
        };
        // Every entity subset, and every component subset both enabled and disabled.
        for mask in 0..1 << ENTITY.len() {
            check(
                &subset(&ENTITY, mask),
                &subset(&COMPONENT, mask),
                mask & (1 << COMPONENT.len()) != 0,
            );
        }
        check(
            ",boss_centipede_active,,boss_centipede_active,",
            ",disabled_at_start,,disabled_at_start,",
            true,
        );
        check(
            " ew_client,egg_item ,ew_des_lua,Слог,polymorphable_not",
            "xdisabled,disabled , activate,SHOP_COST",
            false,
        );
        check(",,,", ",,,", true);
        LUA.lua_close(raw);
    }
}
