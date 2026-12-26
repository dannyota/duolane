pub fn recorded(claims: &[Option<&str>]) -> String {
    let mut bytes = b"duolane:recorded-login\0".to_vec();
    for claim in claims {
        bytes.push(u8::from(claim.is_some()));
        let claim = claim.unwrap_or_default();
        bytes.extend((claim.len() as u64).to_be_bytes());
        bytes.extend(claim.as_bytes());
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let hex = digest.as_ref().iter().map(|byte| format!("{byte:02x}"));
    hex.collect()
}
