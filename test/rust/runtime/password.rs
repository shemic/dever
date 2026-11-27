use dever_runtime::{crypto, value::secret::Secret};

#[test]
fn passwords_use_the_existing_profile_and_distinguish_mismatch_from_invalid_hash() {
    let password = Secret::from_input(b"test-only-password".to_vec());
    let wrong = Secret::from_input(b"other-test-password".to_vec());
    let encoded = crypto::password_hash(&password).unwrap();
    assert!(encoded.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert_eq!(crypto::password_verify(&password, &encoded), Ok(true));
    assert_eq!(crypto::password_verify(&wrong, &encoded), Ok(false));
    assert!(crypto::password_verify(&password, "not a hash").is_err());
    let other = crypto::password_hash(&password).unwrap();
    assert_ne!(encoded, other, "each hash must use a fresh salt");
}

#[test]
fn password_costs_and_missing_parameters_fail_before_expensive_work() {
    let password = Secret::from_input(b"test-only-password".to_vec());
    let encoded =
        "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    for invalid in [
        encoded.replace("m=19456", "m=19457"),
        encoded.replace("t=2", "t=3"),
        encoded.replace("p=1", "p=2"),
        encoded.replace("p=1", "p=536870912"),
        encoded.replace("p=1", "p=0"),
        encoded.replace("p=1", "p=invalid"),
        encoded.replace("m=19456,", ""),
        encoded.replace("t=2,", ""),
        encoded.replace(",p=1", ""),
        encoded.replace("$v=19$", "$v=16$"),
        encoded.replace("argon2id", "argon2i"),
        encoded.replace("p=1", "p=1,data=YQ"),
        encoded.replace("p=1", "p=1,keyid=YQ"),
        "x".repeat(257),
    ] {
        assert!(
            crypto::password_verify(&password, &invalid).is_err(),
            "{invalid}"
        );
    }
}
