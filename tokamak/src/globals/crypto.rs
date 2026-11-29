#![allow(clippy::needless_pass_by_value)]

mod aes;
mod agreement;
mod bignum;
mod cipher;
mod common;
mod curves;
mod diffie_hellman;
mod digest;
mod hash;
mod host_keys;
mod keys;
mod private_key;
mod public_key;
mod rsa;
mod rsa_encryption;
mod secrets;
mod signatures;
mod subtle_aes;

tokamak_macros::host_functions! {
    pub(super),
    "digest" => digest::digest,
    "cryptoCreateDigest" => digest::create,
    "cryptoAesGcm" => subtle_aes::aes_gcm,
    "cryptoCreateCipher" => cipher::create,
    "cryptoTimingSafeEqual" => secrets::timing_safe_equal,
    "cryptoPbkdf2" => secrets::pbkdf2,
    "cryptoHkdf" => secrets::hkdf,
    "cryptoGenerateKey" => host_keys::host_generate_key,
    "cryptoImportKey" => host_keys::host_import_key,
    "cryptoExportKey" => host_keys::host_export_key,
    "cryptoSign" => signatures::host_sign,
    "cryptoVerify" => signatures::host_verify,
    "cryptoEncrypt" => rsa_encryption::host_encrypt,
    "cryptoDecrypt" => rsa_encryption::host_decrypt,
    "cryptoDerive" => agreement::host_derive,
    "cryptoCheckPrime" => diffie_hellman::host_check_prime,
    "cryptoGeneratePrime" => diffie_hellman::host_generate_prime,
    "cryptoScrypt" => secrets::host_scrypt,
    "cryptoEcdhPublic" => agreement::host_ecdh_public,
    "cryptoEcdhCompute" => agreement::host_ecdh_compute,
    "cryptoEcdhConvert" => agreement::host_ecdh_convert,
    "cryptoDhParams" => diffie_hellman::host_dh_params,
    "cryptoDhGenerate" => diffie_hellman::host_dh_generate,
    "cryptoDhCompute" => diffie_hellman::host_dh_compute,
    "cryptoRsaLegacyPrivateEncrypt" => rsa_encryption::host_rsa_legacy_private_encrypt,
    "cryptoRsaLegacyPublicDecrypt" => rsa_encryption::host_rsa_legacy_public_decrypt,
}
