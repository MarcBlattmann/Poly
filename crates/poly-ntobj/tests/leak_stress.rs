use poly_ntobj::access::{EVENT_ALL_ACCESS, MUTANT_ALL_ACCESS, SEMAPHORE_ALL_ACCESS};
use poly_ntobj::{
    Caller, EventType, HandleFlags, NewObject, OBJ_CASE_INSENSITIVE, OBJ_INHERIT, ObjectAttributes, ObjectManager,
    ObjectType, ProcessId, ThreadRef, Timeout, WaitOutcome, WaitType,
};
use poly_security::token::Token;

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn process_exit_churn_reclaims_all_objects_handles_tokens_and_sds() {
    let mut om = ObjectManager::new();
    let baseline_objects = om.object_count();
    assert_eq!(om.process_count(), 0);
    assert_eq!(om.thread_count(), 0);
    assert_eq!(om.pending_waits(), 0);
    assert_eq!(om.security.token_count(), 0);
    assert_eq!(om.security.sd_count(), 0);

    for cycle in 0u32..150 {
        let p1 = ProcessId(100 + cycle * 2);
        let p2 = ProcessId(101 + cycle * 2);
        let t1 = ThreadRef((1000 + cycle * 2) as u64);
        let t2 = ThreadRef((1001 + cycle * 2) as u64);

        om.create_process(p1, None).unwrap();
        let c1 = Caller::user(p1, t1);

        // Assign primary and impersonation tokens (exercises token + SD + refcount cleanup).
        let (ptok_id, ptok_obj) = om.new_token(Token::poly_user(), t1).unwrap();
        om.set_process_token(p1, ptok_id).unwrap();
        om.dereference(ptok_obj).unwrap();

        let (ttok_id, ttok_obj) = om.new_token(Token::poly_user(), t1).unwrap();
        om.set_thread_token(t1, Some(ttok_id)).unwrap();
        om.dereference(ttok_obj).unwrap();

        // Create named and unnamed events, owned mutant, semaphore, and opaque section.
        let ev_name = utf16(&format!("\\BaseNamedObjects\\StressEv_{cycle}"));
        let ev_attrs = ObjectAttributes {
            root: None,
            name: Some(&ev_name),
            attributes: OBJ_CASE_INSENSITIVE | OBJ_INHERIT,
            security: None,
        };
        let ev = om.nt_create_event(&c1, &ev_attrs, EVENT_ALL_ACCESS, EventType::Notification, false).unwrap();

        let mut_name = utf16(&format!("\\BaseNamedObjects\\StressMut_{cycle}"));
        let mut_attrs = ObjectAttributes {
            root: None,
            name: Some(&mut_name),
            attributes: OBJ_CASE_INSENSITIVE | OBJ_INHERIT,
            security: None,
        };
        let mut_created = om.nt_create_mutant(&c1, &mut_attrs, MUTANT_ALL_ACCESS, true).unwrap();

        let sem_attrs = ObjectAttributes::default();
        let sem = om.nt_create_semaphore(&c1, &sem_attrs, SEMAPHORE_ALL_ACCESS, 0, 4).unwrap();

        // Protect one handle from close to make sure destroy_process still reclaims it.
        om.set_handle_flags(&c1, sem.handle, HandleFlags { inherit: false, protect_from_close: true }).unwrap();

        // Opaque section handle.
        let sec_obj = om
            .new_object(
                NewObject::Opaque { kind: ObjectType::Section, cookie: u64::from(cycle), signaled: None, parse: false },
                t1,
            )
            .unwrap();
        let _sec_h = om.open_by_pointer(&c1, sec_obj, 0x000F_001F, 0).unwrap();
        om.dereference(sec_obj).unwrap();

        // Inherit handles into child process p2, and have t2 block on the mutant owned by t1 + event.
        om.create_process_with(p2, Some(p1), None).unwrap();
        let wait_out =
            om.wait_objects(t2, &[mut_created.object, ev.object], WaitType::Any, false, Timeout::Infinite).unwrap();
        assert!(matches!(wait_out, WaitOutcome::Blocked(_)));

        // Abrupt kill: terminate t1 (abandons mutant, wakes t2, drops t1's impersonation token),
        // then terminate t2 (cleans up any queued wake for t2) and destroy both processes.
        om.thread_terminated(t1);
        om.thread_terminated(t2);
        om.destroy_process(p1).unwrap();
        om.destroy_process(p2).unwrap();

        while om.pop_deleted().is_some() {}
        while om.pop_cleaned().is_some() {}
        while om.pop_wake().is_some() {}

        assert_eq!(om.object_count(), baseline_objects, "object leak on cycle {cycle}");
        assert_eq!(om.process_count(), 0, "process leak on cycle {cycle}");
        assert_eq!(om.thread_count(), 0, "thread leak on cycle {cycle}");
        assert_eq!(om.pending_waits(), 0, "wait leak on cycle {cycle}");
        assert_eq!(om.wake_count(), 0, "wake leak on cycle {cycle}");
        assert_eq!(om.security.token_count(), 0, "token leak on cycle {cycle}");
        assert_eq!(om.security.sd_count(), 0, "security descriptor leak on cycle {cycle}");
        assert_eq!(om.security.object_path_count(), 0, "object_path leak on cycle {cycle}");
        assert_eq!(om.security.process_token_count(), 0, "process token leak on cycle {cycle}");
        assert_eq!(om.security.thread_token_count(), 0, "thread token leak on cycle {cycle}");
    }
}

#[test]
fn failed_named_create_handle_does_not_orphan_object_in_directory() {
    let mut om = ObjectManager::new();
    let baseline = om.object_count();
    // ProcessId(999) has no handle table, so new_handle fails with STATUS_INVALID_PARAMETER.
    let ghost = Caller::user(ProcessId(999), ThreadRef(1));
    let name = utf16("\\BaseNamedObjects\\OrphanCheck");
    let attrs = ObjectAttributes { root: None, name: Some(&name), attributes: OBJ_CASE_INSENSITIVE, security: None };
    let res = om.nt_create_event(&ghost, &attrs, EVENT_ALL_ACCESS, EventType::Notification, false);
    assert!(res.is_err());
    assert_eq!(om.object_count(), baseline, "failed create must not leave orphaned object in directory");
    assert_eq!(om.security.sd_count(), 0, "failed create must not leak SD");
}
