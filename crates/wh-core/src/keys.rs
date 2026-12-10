use crate::{CoreError, MachineId};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

/// A machine's ed25519 signing key. The public half is the machine id.
pub struct MachineKey(SigningKey);

impl MachineKey {
    pub fn generate() -> Self {
        Self(SigningKey::from_bytes(&crate::random_bytes::<32>()))
    }

    pub fn from_hex(s: &str) -> Result<Self, CoreError> {
        let bytes: [u8; 32] = hex::decode(s.trim())
            .map_err(|e| CoreError::Key(e.to_string()))?
            .try_into()
            .map_err(|_| CoreError::Key("signing key must be 32 bytes".into()))?;
        Ok(Self(SigningKey::from_bytes(&bytes)))
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0.to_bytes())
    }

    pub fn machine_id(&self) -> MachineId {
        hex::encode(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, msg: &[u8]) -> String {
        hex::encode(self.0.sign(msg).to_bytes())
    }
}

/// Check `sig_hex` over `msg` against the public key encoded in `machine_id`.
pub fn verify(machine_id: &str, msg: &[u8], sig_hex: &str) -> bool {
    let Ok(pk) = hex::decode(machine_id) else { return false };
    let Ok(pk): Result<[u8; 32], _> = pk.try_into() else { return false };
    let Ok(vk) = VerifyingKey::from_bytes(&pk) else { return false };
    let Ok(sig) = hex::decode(sig_hex) else { return false };
    let Ok(sig): Result<[u8; 64], _> = sig.try_into() else { return false };
    vk.verify(msg, &Signature::from_bytes(&sig)).is_ok()
}
