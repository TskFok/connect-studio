//! 各工作台测试共用的夹具。

use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING},
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut result = vec![tag];
    if content.len() < 128 {
        result.push(content.len() as u8);
    } else {
        let bytes = content.len().to_be_bytes();
        let length = &bytes[bytes.iter().position(|value| *value != 0).unwrap()..];
        result.push(0x80 | length.len() as u8);
        result.extend(length);
    }
    result.extend(content);
    result
}

/// 临时密钥和自签名证书，主机名为 `localhost`。
///
/// 每次调用都重新生成，只在内存中使用，不存储私钥 fixture。
pub(crate) fn ephemeral_certificate() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let random = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
    let key =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &random).unwrap();
    let signature_algorithm = der(
        0x30,
        &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02],
    );
    let name = der(
        0x30,
        &der(
            0x31,
            &der(
                0x30,
                &[vec![0x06, 0x03, 0x55, 0x04, 0x03], der(0x0c, b"localhost")].concat(),
            ),
        ),
    );
    let public_key_algorithm = der(
        0x30,
        &[
            0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48,
            0xce, 0x3d, 0x03, 0x01, 0x07,
        ],
    );
    let public_key = der(
        0x30,
        &[
            public_key_algorithm,
            der(
                0x03,
                &[vec![0], key.public_key().as_ref().to_vec()].concat(),
            ),
        ]
        .concat(),
    );
    let tbs = der(
        0x30,
        &[
            vec![0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x01, 0x01],
            signature_algorithm.clone(),
            name.clone(),
            der(
                0x30,
                &[der(0x17, b"200101000000Z"), der(0x17, b"491231235959Z")].concat(),
            ),
            name,
            public_key,
            // subjectAltName: DNS:localhost，供校验主机名的 CA 模式测试使用。
            der(
                0xa3,
                &der(
                    0x30,
                    &der(
                        0x30,
                        &[
                            vec![0x06, 0x03, 0x55, 0x1d, 0x11],
                            der(0x04, &der(0x30, &der(0x82, b"localhost"))),
                        ]
                        .concat(),
                    ),
                ),
            ),
        ]
        .concat(),
    );
    let signature = key.sign(&random, &tbs).unwrap();
    let certificate = der(
        0x30,
        &[
            tbs,
            signature_algorithm,
            der(0x03, &[vec![0], signature.as_ref().to_vec()].concat()),
        ]
        .concat(),
    );
    (
        CertificateDer::from(certificate),
        PrivatePkcs8KeyDer::from(pkcs8.as_ref().to_vec()).into(),
    )
}
