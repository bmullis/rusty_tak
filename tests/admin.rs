use rusty_tak::{admin::Admin, device, https::Request};
use serde_json::json;
use std::fs;

const ADMIN: &str = "synthetic-admin-token-for-tests-only-0001";
const VIEWER: &str = "synthetic-viewer-token-for-tests-only-0002";

fn request(
    admin: &Admin,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: serde_json::Value,
) -> rusty_tak::https::Response {
    let mut headers = vec![("content-type".into(), "application/json".into())];
    if let Some(token) = token {
        headers.push(("authorization".into(), format!("Bearer {token}")));
    }
    admin.handle(Request {
        method: method.into(),
        target: path.into(),
        headers,
        body: serde_json::to_vec(&body).unwrap(),
        verified_client_leaf: Some(vec![1, 2, 3]),
    })
}

#[test]
fn operator_boundary_and_atomic_local_identity_policy() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("devices.db");
    let store = device::Store::init(&db).unwrap();
    let operators = dir.path().join("operators.json");
    fs::write(&operators, serde_json::to_vec(&json!({device::identity(ADMIN.as_bytes()):"admin",device::identity(VIEWER.as_bytes()):"non-admin"})).unwrap()).unwrap();
    let admin = Admin::open(&db, &operators).unwrap();
    for (method, path) in [
        ("GET", "/admin/api/users"),
        ("POST", "/admin/api/users"),
        ("PUT", "/admin/api/groups"),
    ] {
        assert_eq!(request(&admin, None, method, path, json!({})).status, 401);
        assert_eq!(
            request(&admin, Some(VIEWER), method, path, json!({})).status,
            403
        );
    }
    assert!(store.list().unwrap().is_empty());
    let cert = rcgen::generate_simple_self_signed(vec!["synthetic".into()])
        .unwrap()
        .cert;
    let id = device::identity(cert.der());
    let body = json!({"name":"synthetic-local","certificate":cert.pem()});
    assert_eq!(
        request(
            &admin,
            Some(ADMIN),
            "POST",
            "/admin/api/users",
            body.clone()
        )
        .status,
        204
    );
    assert_eq!(
        request(&admin, Some(ADMIN), "POST", "/admin/api/users", body).status,
        400
    );
    assert_eq!(
        request(
            &admin,
            Some(ADMIN),
            "POST",
            "/admin/api/users",
            json!({"name":"alias","certificate":cert.pem()})
        )
        .status,
        400
    );
    assert_eq!(store.list().unwrap().len(), 1);
    rusty_tak::channel::command(&[
        "create".into(),
        "--store".into(),
        db.to_str().unwrap().into(),
        "--name".into(),
        "alpha".into(),
    ])
    .unwrap();
    let group = json!({"name":"synthetic-local","group":"alpha","mode":"both"});
    assert_eq!(
        request(
            &admin,
            Some(VIEWER),
            "PUT",
            "/admin/api/groups",
            group.clone()
        )
        .status,
        403
    );
    assert!(!store.can_relay(&id, &id).unwrap());
    assert_eq!(
        request(&admin, Some(ADMIN), "PUT", "/admin/api/groups", group).status,
        204
    );
    assert!(store.can_relay(&id, &id).unwrap());
    assert_eq!(
        request(
            &admin,
            Some(ADMIN),
            "PUT",
            "/admin/api/groups",
            json!({"name":"directory-user","group":"alpha","mode":"both"})
        )
        .status,
        400
    );
    store.disable(&id).unwrap();
    assert_eq!(
        request(
            &admin,
            Some(ADMIN),
            "POST",
            "/admin/api/users",
            json!({"name":"alias","certificate":cert.pem()})
        )
        .status,
        400
    );
    assert!(store.authorize(&id).is_err());
    assert_eq!(
        request(
            &admin,
            Some(ADMIN),
            "PUT",
            "/admin/api/groups",
            json!({"name":"synthetic-local","group":"alpha","mode":"send"})
        )
        .status,
        400
    );
    let reopened = Admin::open(&db, &operators).unwrap();
    let response = request(
        &reopened,
        Some(ADMIN),
        "GET",
        "/admin/api/users",
        json!(null),
    );
    let users: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(users[0]["name"], "synthetic-local");
    assert_eq!(users[0]["enabled"], false);
}
