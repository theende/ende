// Copyright 2018-2026 the Deno authors. MIT license.

import {
  assert,
  assertEquals,
  assertNotEquals,
  assertRejects,
  assertThrows,
} from "./test_util.ts";

// https://github.com/denoland/deno/issues/11664
Deno.test(async function testImportArrayBufferKey() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);

  // deno-fmt-ignore
  const key = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);

  const cryptoKey = await subtle.importKey(
    "raw",
    key.buffer,
    { name: "HMAC", hash: "SHA-1" },
    true,
    ["sign"],
  );
  assert(cryptoKey);

  // Test key usage
  await subtle.sign({ name: "HMAC" }, cryptoKey, new Uint8Array(8));
});

Deno.test(async function testSignVerify() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);
  for (const algorithm of ["RSA-PSS", "RSASSA-PKCS1-v1_5"]) {
    for (
      const hash of [
        "SHA-1",
        "SHA-256",
        "SHA-384",
        "SHA-512",
      ]
    ) {
      const keyPair = await subtle.generateKey(
        {
          name: algorithm,
          modulusLength: 2048,
          publicExponent: new Uint8Array([1, 0, 1]),
          hash,
        },
        true,
        ["sign", "verify"],
      );

      const data = new Uint8Array([1, 2, 3]);

      const signAlgorithm = { name: algorithm, saltLength: 32 };

      const signature = await subtle.sign(
        signAlgorithm,
        keyPair.privateKey,
        data,
      );

      assert(signature);
      assert(signature.byteLength > 0);
      assert(signature.byteLength % 8 == 0);
      assert(signature instanceof ArrayBuffer);

      const verified = await subtle.verify(
        signAlgorithm,
        keyPair.publicKey,
        signature,
        data,
      );
      assert(verified);
    }
  }
});

// deno-fmt-ignore
const plainText = new Uint8Array([95, 77, 186, 79, 50, 12, 12, 232, 118, 114, 90, 252, 229, 251, 210, 91, 248, 62, 90, 113, 37, 160, 140, 175, 231, 60, 62, 186, 196, 33, 119, 157, 249, 213, 93, 24, 12, 58, 233, 148, 38, 69, 225, 216, 47, 238, 140, 157, 41, 75, 60, 177, 160, 138, 153, 49, 32, 27, 60, 14, 129, 252, 71, 202, 207, 131, 21, 162, 175, 102, 50, 65, 19, 195, 182, 98, 48, 195, 70, 8, 196, 244, 89, 54, 52, 206, 2, 178, 103, 54, 34, 119, 240, 168, 64, 202, 116, 188, 61, 26, 98, 54, 149, 44, 94, 215, 170, 248, 168, 254, 203, 221, 250, 117, 132, 230, 151, 140, 234, 93, 42, 91, 159, 183, 241, 180, 140, 139, 11, 229, 138, 48, 82, 2, 117, 77, 131, 118, 16, 115, 116, 121, 60, 240, 38, 170, 238, 83, 0, 114, 125, 131, 108, 215, 30, 113, 179, 69, 221, 178, 228, 68, 70, 255, 197, 185, 1, 99, 84, 19, 137, 13, 145, 14, 163, 128, 152, 74, 144, 25, 16, 49, 50, 63, 22, 219, 204, 157, 107, 225, 104, 184, 72, 133, 56, 76, 160, 62, 18, 96, 10, 193, 194, 72, 2, 138, 243, 114, 108, 201, 52, 99, 136, 46, 168, 192, 42, 171]);

// Passing
const hashPlainTextVector = [
  {
    hash: "SHA-1",
    plainText: plainText.slice(0, 214),
  },
  {
    hash: "SHA-256",
    plainText: plainText.slice(0, 190),
  },
  {
    hash: "SHA-384",
    plainText: plainText.slice(0, 158),
  },
  {
    hash: "SHA-512",
    plainText: plainText.slice(0, 126),
  },
];

Deno.test(async function testEncryptDecrypt() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);
  for (
    const { hash, plainText } of hashPlainTextVector
  ) {
    const keyPair = await subtle.generateKey(
      {
        name: "RSA-OAEP",
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash,
      },
      true,
      ["encrypt", "decrypt"],
    );

    const encryptAlgorithm = { name: "RSA-OAEP" };
    const cipherText = await subtle.encrypt(
      encryptAlgorithm,
      keyPair.publicKey,
      plainText,
    );

    assert(cipherText);
    assert(cipherText.byteLength > 0);
    assertEquals(cipherText.byteLength * 8, 2048);
    assert(cipherText instanceof ArrayBuffer);

    const decrypted = await subtle.decrypt(
      encryptAlgorithm,
      keyPair.privateKey,
      cipherText,
    );
    assert(decrypted);
    assert(decrypted instanceof ArrayBuffer);
    assertEquals(new Uint8Array(decrypted), plainText);

    const badPlainText = new Uint8Array(plainText.byteLength + 1);
    badPlainText.set(plainText, 0);
    badPlainText.set(new Uint8Array([32]), plainText.byteLength);
    await assertRejects(async () => {
      // Should fail
      await subtle.encrypt(
        encryptAlgorithm,
        keyPair.publicKey,
        badPlainText,
      );
      throw new TypeError("unreachable");
    }, DOMException);
  }
});

Deno.test(async function testRsaOaepLabelBytes() {
  const subtle = globalThis.crypto.subtle;
  const keyPair = await subtle.generateKey(
    {
      name: "RSA-OAEP",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["encrypt", "decrypt"],
  );
  const data = new TextEncoder().encode("Secret Message");
  const labels = [
    new Uint8Array([0x80]),
    new Uint8Array([0x81]),
    new TextEncoder().encode("ordinary label"),
  ];
  const cipherTexts: ArrayBuffer[] = [];

  for (const label of labels) {
    const cipherText = await subtle.encrypt(
      { name: "RSA-OAEP", label },
      keyPair.publicKey,
      data,
    );
    cipherTexts.push(cipherText);

    const decrypted = await subtle.decrypt(
      { name: "RSA-OAEP", label },
      keyPair.privateKey,
      cipherText,
    );
    assertEquals(new Uint8Array(decrypted), data);
  }

  await assertRejects(
    () =>
      subtle.decrypt(
        { name: "RSA-OAEP", label: labels[1] },
        keyPair.privateKey,
        cipherTexts[0],
      ),
    DOMException,
  );
  await assertRejects(
    () =>
      subtle.decrypt(
        { name: "RSA-OAEP", label: labels[0] },
        keyPair.privateKey,
        cipherTexts[1],
      ),
    DOMException,
  );
});

Deno.test(async function testGenerateRSAKey() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);

  const keyPair = await subtle.generateKey(
    {
      name: "RSA-PSS",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );

  assert(keyPair.privateKey);
  assert(keyPair.publicKey);
  assertEquals(keyPair.privateKey.extractable, true);
  assert(keyPair.privateKey.usages.includes("sign"));
});

Deno.test(async function testGenerateHMACKey() {
  const key = await globalThis.crypto.subtle.generateKey(
    {
      name: "HMAC",
      hash: "SHA-512",
    },
    true,
    ["sign", "verify"],
  );

  assert(key);
  assertEquals(key.extractable, true);
  assert(key.usages.includes("sign"));
});

Deno.test(async function testECDSASignVerify() {
  const key = await globalThis.crypto.subtle.generateKey(
    {
      name: "ECDSA",
      namedCurve: "P-384",
    },
    true,
    ["sign", "verify"],
  );

  const encoder = new TextEncoder();
  const encoded = encoder.encode("Hello, World!");
  const signature = await globalThis.crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-384" },
    key.privateKey,
    encoded,
  );

  assert(signature);
  assert(signature instanceof ArrayBuffer);

  const verified = await globalThis.crypto.subtle.verify(
    { hash: { name: "SHA-384" }, name: "ECDSA" },
    key.publicKey,
    signature,
    encoded,
  );
  assert(verified);
});

// Tests the "bad paths" as a temporary replacement for sign_verify/ecdsa WPT.
Deno.test(async function testECDSASignVerifyFail() {
  const key = await globalThis.crypto.subtle.generateKey(
    {
      name: "ECDSA",
      namedCurve: "P-384",
    },
    true,
    ["sign", "verify"],
  );

  const encoded = new Uint8Array([1]);
  // Signing with a public key (InvalidAccessError)
  await assertRejects(async () => {
    await globalThis.crypto.subtle.sign(
      { name: "ECDSA", hash: "SHA-384" },
      key.publicKey,
      new Uint8Array([1]),
    );
    throw new TypeError("unreachable");
  }, DOMException);

  // Do a valid sign for later verifying.
  const signature = await globalThis.crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-384" },
    key.privateKey,
    encoded,
  );

  // Verifying with a private key (InvalidAccessError)
  await assertRejects(async () => {
    await globalThis.crypto.subtle.verify(
      { hash: { name: "SHA-384" }, name: "ECDSA" },
      key.privateKey,
      signature,
      encoded,
    );
    throw new TypeError("unreachable");
  }, DOMException);
});

// https://github.com/denoland/deno/issues/11313
Deno.test(async function testSignRSASSAKey() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);

  const keyPair = await subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );

  assert(keyPair.privateKey);
  assert(keyPair.publicKey);
  assertEquals(keyPair.privateKey.extractable, true);
  assert(keyPair.privateKey.usages.includes("sign"));

  const encoder = new TextEncoder();
  const encoded = encoder.encode("Hello, World!");

  const signature = await globalThis.crypto.subtle.sign(
    { name: "RSASSA-PKCS1-v1_5" },
    keyPair.privateKey,
    encoded,
  );

  assert(signature);
});

// deno-fmt-ignore
const rawKey = new Uint8Array([
  1, 2, 3, 4, 5, 6, 7, 8,
  9, 10, 11, 12, 13, 14, 15, 16
]);

const jwk: JsonWebKey = {
  kty: "oct",
  // unpadded base64 for rawKey.
  k: "AQIDBAUGBwgJCgsMDQ4PEA",
  alg: "HS256",
  ext: true,
  "key_ops": ["sign"],
};

Deno.test(async function subtleCryptoHmacImportExport() {
  const key1 = await crypto.subtle.importKey(
    "raw",
    rawKey,
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign"],
  );
  const key2 = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign"],
  );
  const actual1 = await crypto.subtle.sign(
    { name: "HMAC" },
    key1,
    new Uint8Array([1, 2, 3, 4]),
  );

  const actual2 = await crypto.subtle.sign(
    { name: "HMAC" },
    key2,
    new Uint8Array([1, 2, 3, 4]),
  );
  // deno-fmt-ignore
  const expected = new Uint8Array([
    59, 170, 255, 216, 51, 141, 51, 194,
    213, 48, 41, 191, 184, 40, 216, 47,
    130, 165, 203, 26, 163, 43, 38, 71,
    23, 122, 222, 1, 146, 46, 182, 87,
  ]);
  assertEquals(
    new Uint8Array(actual1),
    expected,
  );
  assertEquals(
    new Uint8Array(actual2),
    expected,
  );

  const exportedKey1 = await crypto.subtle.exportKey("raw", key1);
  assertEquals(new Uint8Array(exportedKey1), rawKey);

  const exportedKey2 = await crypto.subtle.exportKey("jwk", key2);
  assertEquals(exportedKey2, jwk);
});

// https://github.com/denoland/deno/issues/12085
Deno.test(async function generateImportHmacJwk() {
  const key = await crypto.subtle.generateKey(
    {
      name: "HMAC",
      hash: "SHA-512",
    },
    true,
    ["sign"],
  );
  assert(key);
  assertEquals(key.type, "secret");
  assertEquals(key.extractable, true);
  assertEquals(key.usages, ["sign"]);

  const exportedKey = await crypto.subtle.exportKey("jwk", key);
  assertEquals(exportedKey.kty, "oct");
  assertEquals(exportedKey.alg, "HS512");
  assertEquals(exportedKey.key_ops, ["sign"]);
  assertEquals(exportedKey.ext, true);
  assert(typeof exportedKey.k == "string");
  assertEquals(exportedKey.k!.length, 171);
});

// 2048-bits publicExponent=65537
const pkcs8TestVectors = [
  // rsaEncryption
  { pem: "tests/testdata/webcrypto/id_rsaEncryption.pem", hash: "SHA-256" },
];

Deno.test({ permissions: { read: true } }, async function importRsaPkcs8() {
  const pemHeader = "-----BEGIN PRIVATE KEY-----";
  const pemFooter = "-----END PRIVATE KEY-----";
  for (const { pem, hash } of pkcs8TestVectors) {
    const keyFile = await Deno.readTextFile(pem);
    const pemContents = keyFile.substring(
      pemHeader.length,
      keyFile.length - pemFooter.length,
    );
    const binaryDerString = atob(pemContents);
    const binaryDer = new Uint8Array(binaryDerString.length);
    for (let i = 0; i < binaryDerString.length; i++) {
      binaryDer[i] = binaryDerString.charCodeAt(i);
    }

    const key = await crypto.subtle.importKey(
      "pkcs8",
      binaryDer,
      { name: "RSA-PSS", hash },
      true,
      ["sign"],
    );

    assert(key);
    assertEquals(key.type, "private");
    assertEquals(key.extractable, true);
    assertEquals(key.usages, ["sign"]);
    const algorithm = key.algorithm as RsaHashedKeyAlgorithm;
    assertEquals(algorithm.name, "RSA-PSS");
    assertEquals(algorithm.hash.name, hash);
    assertEquals(algorithm.modulusLength, 2048);
    assertEquals(algorithm.publicExponent, new Uint8Array([1, 0, 1]));
  }
});

const nonInteroperableVectors = [
  // id-RSASSA-PSS (sha256)
  // `openssl genpkey -algorithm rsa-pss -pkeyopt rsa_pss_keygen_md:sha256 -out id_rsassaPss.pem`
  { pem: "tests/testdata/webcrypto/id_rsassaPss.pem", hash: "SHA-256" },
  // id-RSASSA-PSS (default parameters)
  // `openssl genpkey -algorithm rsa-pss -out id_rsassaPss.pem`
  {
    pem: "tests/testdata/webcrypto/id_rsassaPss_default.pem",
    hash: "SHA-1",
  },
  // id-RSASSA-PSS (default hash)
  // `openssl genpkey -algorithm rsa-pss -pkeyopt rsa_pss_keygen_saltlen:30 -out rsaPss_saltLen_30.pem`
  {
    pem: "tests/testdata/webcrypto/id_rsassaPss_saltLen_30.pem",
    hash: "SHA-1",
  },
];

Deno.test(
  { permissions: { read: true } },
  async function importNonInteroperableRsaPkcs8() {
    const pemHeader = "-----BEGIN PRIVATE KEY-----";
    const pemFooter = "-----END PRIVATE KEY-----";
    for (const { pem, hash } of nonInteroperableVectors) {
      const keyFile = await Deno.readTextFile(pem);
      const pemContents = keyFile.substring(
        pemHeader.length,
        keyFile.length - pemFooter.length,
      );
      const binaryDerString = atob(pemContents);
      const binaryDer = new Uint8Array(binaryDerString.length);
      for (let i = 0; i < binaryDerString.length; i++) {
        binaryDer[i] = binaryDerString.charCodeAt(i);
      }

      await assertRejects(
        () =>
          crypto.subtle.importKey(
            "pkcs8",
            binaryDer,
            { name: "RSA-PSS", hash },
            true,
            ["sign"],
          ),
        DOMException,
        "unsupported algorithm",
      );
    }
  },
);

// deno-fmt-ignore
const asn1AlgorithmIdentifier = new Uint8Array([
  0x02, 0x01, 0x00, // INTEGER
  0x30, 0x0d, // SEQUENCE (2 elements)
  0x06, 0x09, // OBJECT IDENTIFIER
  0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, // 1.2.840.113549.1.1.1 (rsaEncryption)
  0x05, 0x00, // NULL
]);

Deno.test(async function rsaExport() {
  for (const algorithm of ["RSASSA-PKCS1-v1_5", "RSA-PSS", "RSA-OAEP"]) {
    const keyPair = await crypto.subtle.generateKey(
      {
        name: algorithm,
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash: "SHA-256",
      },
      true,
      algorithm !== "RSA-OAEP" ? ["sign", "verify"] : ["encrypt", "decrypt"],
    );

    assert(keyPair.privateKey);
    assert(keyPair.publicKey);
    assertEquals(keyPair.privateKey.extractable, true);

    const exportedPrivateKey = await crypto.subtle.exportKey(
      "pkcs8",
      keyPair.privateKey,
    );

    assert(exportedPrivateKey);
    assert(exportedPrivateKey instanceof ArrayBuffer);

    const pkcs8 = new Uint8Array(exportedPrivateKey);
    assert(pkcs8.length > 0);

    assertEquals(
      pkcs8.slice(4, asn1AlgorithmIdentifier.byteLength + 4),
      asn1AlgorithmIdentifier,
    );

    const exportedPublicKey = await crypto.subtle.exportKey(
      "spki",
      keyPair.publicKey,
    );

    const spki = new Uint8Array(exportedPublicKey);
    assert(spki.length > 0);

    assertEquals(
      spki.slice(4, asn1AlgorithmIdentifier.byteLength + 1),
      asn1AlgorithmIdentifier.slice(3),
    );
  }
});

Deno.test(async function testHkdfDeriveBits() {
  const rawKey = crypto.getRandomValues(new Uint8Array(16));
  const key = await crypto.subtle.importKey(
    "raw",
    rawKey,
    { name: "HKDF", hash: "SHA-256" },
    false,
    ["deriveBits"],
  );
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const info = crypto.getRandomValues(new Uint8Array(16));
  const result = await crypto.subtle.deriveBits(
    {
      name: "HKDF",
      hash: "SHA-256",
      salt: salt,
      info: info,
    },
    key,
    128,
  );
  assertEquals(result.byteLength, 128 / 8);
});

Deno.test(async function testHkdfDeriveBitsWithLargeKeySize() {
  const key = await crypto.subtle.importKey(
    "raw",
    new Uint8Array([0x00]),
    "HKDF",
    false,
    ["deriveBits"],
  );
  await assertRejects(
    () =>
      crypto.subtle.deriveBits(
        {
          name: "HKDF",
          hash: "SHA-1",
          salt: new Uint8Array(),
          info: new Uint8Array(),
        },
        key,
        ((20 * 255) << 3) + 8,
      ),
    DOMException,
    "The length provided for HKDF is too large",
  );
});

Deno.test(async function testEcdhDeriveBitsWithShorterLength() {
  const keypair = await crypto.subtle.generateKey(
    {
      name: "ECDH",
      namedCurve: "P-384",
    },
    true,
    ["deriveBits", "deriveKey"],
  );
  const result = await crypto.subtle.deriveBits(
    {
      name: "ECDH",
      public: keypair.publicKey,
    },
    keypair.privateKey,
    256,
  );
  assertEquals(result.byteLength * 8, 256);
});

Deno.test(async function testEcdhDeriveBitsWithLongerLength() {
  const keypair = await crypto.subtle.generateKey(
    {
      name: "ECDH",
      namedCurve: "P-384",
    },
    true,
    ["deriveBits", "deriveKey"],
  );
  await assertRejects(
    () =>
      crypto.subtle.deriveBits(
        {
          name: "ECDH",
          public: keypair.publicKey,
        },
        keypair.privateKey,
        512,
      ),
    DOMException,
    "Invalid length",
  );
});

Deno.test(async function testEcdhDeriveBitsWithNullLength() {
  const keypair = await crypto.subtle.generateKey(
    {
      name: "ECDH",
      namedCurve: "P-384",
    },
    true,
    ["deriveBits", "deriveKey"],
  );
  const result = await crypto.subtle.deriveBits(
    {
      name: "ECDH",
      public: keypair.publicKey,
    },
    keypair.privateKey,
    null,
  );
  assertEquals(result.byteLength * 8, 384);
});

Deno.test(async function testDeriveKey() {
  // Test deriveKey
  const rawKey = crypto.getRandomValues(new Uint8Array(16));
  const key = await crypto.subtle.importKey(
    "raw",
    rawKey,
    "PBKDF2",
    false,
    ["deriveKey", "deriveBits"],
  );

  const salt = crypto.getRandomValues(new Uint8Array(16));
  const derivedKey = await crypto.subtle.deriveKey(
    {
      name: "PBKDF2",
      salt,
      iterations: 1000,
      hash: "SHA-256",
    },
    key,
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign"],
  );

  assert(derivedKey instanceof CryptoKey);
  assertEquals(derivedKey.type, "secret");
  assertEquals(derivedKey.extractable, true);
  assertEquals(derivedKey.usages, ["sign"]);

  const algorithm = derivedKey.algorithm as HmacKeyAlgorithm;
  assertEquals(algorithm.name, "HMAC");
  assertEquals(algorithm.hash.name, "SHA-256");
  assertEquals(algorithm.length, 512);
});

Deno.test(async function testDeriveKeyAesOcb() {
  const subtle = crypto.subtle;
  const rawKey = crypto.getRandomValues(new Uint8Array(16));
  const key = await subtle.importKey(
    "raw",
    rawKey,
    "PBKDF2",
    false,
    ["deriveKey"],
  );

  const salt = crypto.getRandomValues(new Uint8Array(16));
  const derivedKey = await subtle.deriveKey(
    {
      name: "PBKDF2",
      salt,
      iterations: 1000,
      hash: "SHA-256",
    },
    key,
    { name: "AES-OCB", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );

  assert(derivedKey instanceof CryptoKey);
  assertEquals(derivedKey.type, "secret");
  assertEquals(derivedKey.extractable, false);
  assertEquals(derivedKey.usages, ["encrypt", "decrypt"]);
  const algorithm = derivedKey.algorithm as AesKeyAlgorithm;
  assertEquals(algorithm.name, "AES-OCB");
  assertEquals(algorithm.length, 256);

  const iv = crypto.getRandomValues(new Uint8Array(12));
  const plaintext = new TextEncoder().encode("Hello, world!");
  const encrypted = await subtle.encrypt(
    { name: "AES-OCB", iv },
    derivedKey,
    plaintext,
  );
  const decrypted = await subtle.decrypt(
    { name: "AES-OCB", iv },
    derivedKey,
    encrypted,
  );
  assertEquals(new Uint8Array(decrypted), plaintext);
});

Deno.test(async function testAesCbcEncryptDecrypt() {
  const key = await crypto.subtle.generateKey(
    { name: "AES-CBC", length: 128 },
    true,
    ["encrypt", "decrypt"],
  );

  const iv = crypto.getRandomValues(new Uint8Array(16));
  const encrypted = await crypto.subtle.encrypt(
    {
      name: "AES-CBC",
      iv,
    },
    key as CryptoKey,
    new Uint8Array([1, 2, 3, 4, 5, 6]),
  );

  assert(encrypted instanceof ArrayBuffer);
  assertEquals(encrypted.byteLength, 16);

  const decrypted = await crypto.subtle.decrypt(
    {
      name: "AES-CBC",
      iv,
    },
    key as CryptoKey,
    encrypted,
  );

  assert(decrypted instanceof ArrayBuffer);
  assertEquals(decrypted.byteLength, 6);
  assertEquals(new Uint8Array(decrypted), new Uint8Array([1, 2, 3, 4, 5, 6]));
});

Deno.test(async function testAesCtrEncryptDecrypt() {
  async function aesCtrRoundTrip(
    key: CryptoKey,
    counter: Uint8Array<ArrayBuffer>,
    length: number,
    plainText: Uint8Array<ArrayBuffer>,
  ) {
    const cipherText = await crypto.subtle.encrypt(
      {
        name: "AES-CTR",
        counter,
        length,
      },
      key,
      plainText,
    );

    assert(cipherText instanceof ArrayBuffer);
    assertEquals(cipherText.byteLength, plainText.byteLength);
    assertNotEquals(new Uint8Array(cipherText), plainText);

    const decryptedText = await crypto.subtle.decrypt(
      {
        name: "AES-CTR",
        counter,
        length,
      },
      key,
      cipherText,
    );

    assert(decryptedText instanceof ArrayBuffer);
    assertEquals(decryptedText.byteLength, plainText.byteLength);
    assertEquals(new Uint8Array(decryptedText), plainText);
  }
  for (const keySize of [128, 192, 256]) {
    const key = await crypto.subtle.generateKey(
      { name: "AES-CTR", length: keySize },
      true,
      ["encrypt", "decrypt"],
    ) as CryptoKey;

    // test normal operation
    for (const length of [128 /*, 64, 128 */]) {
      const counter = crypto.getRandomValues(new Uint8Array(16));

      await aesCtrRoundTrip(
        key,
        counter,
        length,
        new Uint8Array([1, 2, 3, 4, 5, 6]),
      );
    }

    // test counter-wrapping
    for (const length of [32, 64, 128]) {
      const plaintext1 = crypto.getRandomValues(new Uint8Array(32));
      const counter = new Uint8Array(16);

      // fixed upper part
      for (let off = 0; off < 16 - (length / 8); ++off) {
        counter[off] = off;
      }
      const ciphertext1 = await crypto.subtle.encrypt(
        {
          name: "AES-CTR",
          counter,
          length,
        },
        key,
        plaintext1,
      );

      // Set lower [length] counter bits to all '1's
      for (let off = 16 - (length / 8); off < 16; ++off) {
        counter[off] = 0xff;
      }

      // = [ 1 block of 0x00 + plaintext1 ]
      const plaintext2 = new Uint8Array(48);
      plaintext2.set(plaintext1, 16);

      const ciphertext2 = await crypto.subtle.encrypt(
        {
          name: "AES-CTR",
          counter,
          length,
        },
        key,
        plaintext2,
      );

      // If counter wrapped, 2nd block of ciphertext2 should be equal to 1st block of ciphertext1
      // since ciphertext1 used counter = 0x00...00
      // and ciphertext2 used counter = 0xFF..FF which should wrap to 0x00..00 without affecting
      // higher bits
      assertEquals(
        new Uint8Array(ciphertext1),
        new Uint8Array(ciphertext2).slice(16),
      );
    }
  }
});

// AES-CTR with counter lengths other than 32, 64 and 128 bits. Expected
// values: counter blocks built independently (BigInt, rightmost `length`
// bits incremented mod 2^length per NIST SP 800-38A B.1), each block
// AES-128-ECB-encrypted with OpenSSL 3 (Node.js), XORed with the plaintext.
// Every vector wraps the counter within the data.
const aesCtrKey = "2b7e151628aed2a6abf7158809cf4f3c";
const aesCtrVectors = [
  {
    length: 4,
    counter: "f0f1f2f3f4f5f6f7f8f9fafbfcfdfefe",
    ciphertext:
      "688510645b6ac71931cde70126ac1307fc9dcd608c756aa7eacb0c6ef683bffb" +
      "c0e63d0d18efcab68073d3f970942d2584ebdde2549481fe7debbb10ab52d44c" +
      "1c9c7d54f0ea1c1b37f0d3",
  },
  {
    length: 9,
    counter: "f0f1f2f3f4f5f6f7f8f9fafbfcfda7fe",
    ciphertext:
      "a9796e90bcff5d80184e46df1c2292076f5c6d789647fb51c3a7f4a0ab0d6ea9" +
      "09ed6525195511c17a6069869c456b8c2d5891b777f7f17676e014d8539da097" +
      "dbee8872c6d402068d60e2",
  },
  {
    length: 64,
    counter: "f0f1f2f3f4f5f6f7ffffffffffffffff",
    ciphertext:
      "712f93100e0bc0dfa474b89c0cec28961c3ea9a54ecc713d01e7e72e87ee551d" +
      "8f8ebed1cefc4b14c88cebfd65ac9ee11311923fa03e776ece5afeedb35478dd" +
      "9956eb37d05ff6d3731aee",
  },
  {
    length: 127,
    counter: "ffffffffffffffffffffffffffffffff",
    ciphertext:
      "8af3840246f280f3013976113373a4a3e6d60cfed7cc8da69bd241960975f819" +
      "13f5b7323e6e1b10e45fd8b71fb5a7607137ee72ae33ed23a5eb11c06402c0d1" +
      "a2861dee570a245ada6a95",
  },
];

async function importAesCtrKey(): Promise<CryptoKey> {
  return await crypto.subtle.importKey(
    "raw",
    decodeHex(aesCtrKey),
    "AES-CTR",
    false,
    ["encrypt", "decrypt"],
  );
}

// (Ende only.) Upstream Deno supports only 32-, 64- and 128-bit counters.
Deno.test(async function aesCtrKnownAnswerAnyCounterLength() {
  const key = await importAesCtrKey();
  const plaintext = new Uint8Array(75).map((_, i) => i);
  for (const vector of aesCtrVectors) {
    const params = {
      name: "AES-CTR",
      counter: decodeHex(vector.counter),
      length: vector.length,
    };
    const expected = decodeHex(vector.ciphertext);
    const encrypted = await crypto.subtle.encrypt(params, key, plaintext);
    assertEquals(new Uint8Array(encrypted), expected);
    const decrypted = await crypto.subtle.decrypt(params, key, expected);
    assertEquals(new Uint8Array(decrypted), plaintext);
  }
});

// (Ende only.) NIST SP 800-38A Appendix B: counter blocks must not repeat
// within a message, which the standard incrementing function guarantees
// only for at most 2^length blocks.
Deno.test(async function aesCtrRejectsRepeatedCounterBlocks() {
  const key = await importAesCtrKey();
  const counter = decodeHex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfefe");
  for (const [length, blocks] of [[1, 2], [4, 16], [9, 512]]) {
    const params = { name: "AES-CTR", counter, length };
    // Exactly 2^length blocks, the last one partial, is allowed.
    const fits = new Uint8Array(blocks * 16 - 1);
    await crypto.subtle.encrypt(params, key, fits);
    await crypto.subtle.decrypt(params, key, fits);
    const tooLong = new Uint8Array(blocks * 16 + 1);
    const encryptErr = await assertRejects(
      () => crypto.subtle.encrypt(params, key, tooLong),
      DOMException,
    );
    assertEquals(encryptErr.name, "OperationError");
    const decryptErr = await assertRejects(
      () => crypto.subtle.decrypt(params, key, tooLong),
      DOMException,
    );
    assertEquals(decryptErr.name, "OperationError");
  }
});

Deno.test(async function aesCtrRejectsZeroAndOverlongCounterLength() {
  const key = await importAesCtrKey();
  const counter = new Uint8Array(16);
  for (const length of [0, 129]) {
    const params = { name: "AES-CTR", counter, length };
    const encryptErr = await assertRejects(
      () => crypto.subtle.encrypt(params, key, new Uint8Array(16)),
      DOMException,
    );
    assertEquals(encryptErr.name, "OperationError");
    const decryptErr = await assertRejects(
      () => crypto.subtle.decrypt(params, key, new Uint8Array(16)),
      DOMException,
    );
    assertEquals(decryptErr.name, "OperationError");
  }
});

Deno.test(async function testECDH() {
  for (const keySize of [256, 384]) {
    const keyPair = await crypto.subtle.generateKey(
      {
        name: "ECDH",
        namedCurve: "P-" + keySize,
      },
      true,
      ["deriveBits"],
    );

    const derivedKey = await crypto.subtle.deriveBits(
      {
        name: "ECDH",
        public: keyPair.publicKey,
      },
      keyPair.privateKey,
      keySize,
    );

    assert(derivedKey instanceof ArrayBuffer);
    assertEquals(derivedKey.byteLength, keySize / 8);
  }
});

Deno.test(async function testWrapKey() {
  // Test wrapKey
  const key = await crypto.subtle.generateKey(
    {
      name: "RSA-OAEP",
      modulusLength: 4096,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["wrapKey", "unwrapKey"],
  );

  const hmacKey = await crypto.subtle.generateKey(
    {
      name: "HMAC",
      hash: "SHA-256",
      length: 128,
    },
    true,
    ["sign"],
  );

  const wrappedKey = await crypto.subtle.wrapKey(
    "raw",
    hmacKey,
    key.publicKey,
    {
      name: "RSA-OAEP",
      label: new Uint8Array(8),
    },
  );

  assert(wrappedKey instanceof ArrayBuffer);
  assertEquals(wrappedKey.byteLength, 512);
});

// Doesn't need to cover all cases.
// Only for testing types.
Deno.test(async function testAesKeyGen() {
  const key = await crypto.subtle.generateKey(
    {
      name: "AES-GCM",
      length: 256,
    },
    true,
    ["encrypt", "decrypt"],
  );

  assert(key);
  assertEquals(key.type, "secret");
  assertEquals(key.extractable, true);
  assertEquals(key.usages, ["encrypt", "decrypt"]);
  const algorithm = key.algorithm as AesKeyAlgorithm;
  assertEquals(algorithm.name, "AES-GCM");
  assertEquals(algorithm.length, 256);
});

Deno.test(async function testUnwrapKey() {
  const subtle = crypto.subtle;

  const AES_KEY: AesKeyAlgorithm & AesCbcParams = {
    name: "AES-CBC",
    length: 128,
    iv: new Uint8Array(16),
  };

  const RSA_KEY: RsaHashedKeyGenParams & RsaOaepParams = {
    name: "RSA-OAEP",
    modulusLength: 2048,
    publicExponent: new Uint8Array([1, 0, 1]),
    hash: "SHA-1",
  };

  const aesKey = await subtle.generateKey(AES_KEY, true, [
    "encrypt",
    "decrypt",
  ]);

  const rsaKeyPair = await subtle.generateKey(
    {
      name: "RSA-OAEP",
      hash: "SHA-1",
      publicExponent: new Uint8Array([1, 0, 1]),
      modulusLength: 2048,
    },
    false,
    ["wrapKey", "encrypt", "unwrapKey", "decrypt"],
  );

  const enc = await subtle.wrapKey(
    "raw",
    aesKey,
    rsaKeyPair.publicKey,
    RSA_KEY,
  );
  const unwrappedKey = await subtle.unwrapKey(
    "raw",
    enc,
    rsaKeyPair.privateKey,
    RSA_KEY,
    AES_KEY,
    false,
    ["encrypt", "decrypt"],
  );

  assert(unwrappedKey instanceof CryptoKey);
  assertEquals(unwrappedKey.type, "secret");
  assertEquals(unwrappedKey.extractable, false);
  assertEquals(unwrappedKey.usages, ["encrypt", "decrypt"]);
});

// Regression for https://github.com/denoland/deno/issues/35416 — wrapping a
// JWK with AES-KW used to throw `TypeError: Data must be multiple of 8 bytes`
// because the UTF-8 JSON serialization of the JWK is generally not a multiple
// of 8 bytes. Browsers and Node.js pad the JSON with ASCII spaces before
// running AES-KW; we now do the same.
Deno.test(async function testWrapUnwrapJwkAesKw() {
  const subtle = crypto.subtle;
  for (const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"] as const) {
    const key = await subtle.generateKey(
      { name: "HMAC", hash },
      true,
      ["sign", "verify"],
    );
    const wrappingKey = await subtle.generateKey(
      { name: "AES-KW", length: 256 },
      true,
      ["wrapKey", "unwrapKey"],
    );

    const wrapped = await subtle.wrapKey(
      "jwk",
      key,
      wrappingKey,
      "AES-KW",
    );
    assert(wrapped instanceof ArrayBuffer);
    assertEquals(wrapped.byteLength % 8, 0);

    const unwrapped = await subtle.unwrapKey(
      "jwk",
      wrapped,
      wrappingKey,
      "AES-KW",
      { name: "HMAC", hash },
      true,
      ["sign", "verify"],
    );
    assert(unwrapped instanceof CryptoKey);
    assertEquals(unwrapped.type, "secret");
    assertEquals(unwrapped.usages, ["sign", "verify"]);

    // Round-trip: the unwrapped key must produce the same MAC as the original.
    const data = new TextEncoder().encode("hello, wrap-key");
    const sig1 = new Uint8Array(await subtle.sign("HMAC", key, data));
    const sig2 = new Uint8Array(await subtle.sign("HMAC", unwrapped, data));
    assertEquals(sig1, sig2);
  }
});

Deno.test(async function testDecryptWithInvalidIntializationVector() {
  // deno-fmt-ignore
  const data = new Uint8Array([42,42,42,42,42,42,42,42,42,42,42,42,42,42,42]);
  const key = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    { name: "AES-CBC", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );
  // deno-fmt-ignore
  const initVector = new Uint8Array([0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15]);
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-CBC", iv: initVector },
    key,
    data,
  );
  // deno-fmt-ignore
  const initVector2 = new Uint8Array([15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0]);
  await assertRejects(async () => {
    await crypto.subtle.decrypt(
      { name: "AES-CBC", iv: initVector2 },
      key,
      encrypted,
    );
  }, DOMException);
});

const jwtRSAKeys = {
  "1024": {
    size: 1024,
    publicJWK: {
      kty: "RSA",
      n: "zZn4sRGfjQos56yL_Qy1R9NI-THMnFynn94g5RxA6wGrJh4BJT3x6I9x0IbpS3q-d4ORA6R2vuDMh8dDFRr9RDH6XY-gUScc9U5Jz3UA2KmVfsCbnUPvcAmMV_ENA7_TF0ivVjuIFodyDTx7EKHNVTrHHSlrbt7spbmcivs23Zc",
      e: "AQAB",
    },
    privateJWK: {
      kty: "RSA",
      n: "zZn4sRGfjQos56yL_Qy1R9NI-THMnFynn94g5RxA6wGrJh4BJT3x6I9x0IbpS3q-d4ORA6R2vuDMh8dDFRr9RDH6XY-gUScc9U5Jz3UA2KmVfsCbnUPvcAmMV_ENA7_TF0ivVjuIFodyDTx7EKHNVTrHHSlrbt7spbmcivs23Zc",
      e: "AQAB",
      d: "YqIK_GdH85F-GWZdgfgmv15NE78gOaL5h2g4v7DeM9-JC7A5PHSLKNYn87HFGcC4vv0PBIBRtyCA_mJJfEaGWORVCOXSBpWNepMYpio52n3w5uj5UZEsBnbtZc0EtWhVF2Auqa7VbiKrWcQUEgEI8V0gE5D4tyBg8GXv9975dQE",
      p: "9BrAg5L1zfqGPuWJDuDCBX-TmtZdrOI3Ys4ZaN-yMPlTjwWSEPO0qnfjEZcw2VgXHgJJmbVco6TxckJCmEYqeQ",
      q: "157jDJ1Ya5nmQvTPbhKAPAeMWogxCyaQTkBrp30pEKd6mGSB385hqr4BIk8s3f7MdXpM-USpaZgUoT4o_2VEjw",
      dp:
        "qdd_QUzcaB-6jkKo1Ug-1xKIAgDLFsIjJUUfWt_iHL8ti2Kl2dOnTcCypgebPm5TT1bqHN-agGYAdK5zpX2UiQ",
      dq:
        "hNRfwOSplNfhLvxLUN7a2qA3yYm-1MSz_1DWQP7srlLORlUcYPht2FZmsnEeDcAqynBGPQUcbG2Av_hgHz2OZw",
      qi:
        "zbpJQAhinrxSbVKxBQ2EZGFUD2e3WCXbAJRYpk8HVQ5AA52OhKTicOye2hEHnrgpFKzC8iznTsCG3FMkvwcj4Q",
    },
  },

  "2048": {
    size: 2048,
    publicJWK: {
      kty: "RSA",
      // unpadded base64 for rawKey.
      n: "09eVwAhT9SPBxdEN-74BBeEANGaVGwqH-YglIc4VV7jfhR2by5ivzVq8NCeQ1_ACDIlTDY8CTMQ5E1c1SEXmo_T7q84XUGXf8U9mx6uRg46sV7fF-hkwJR80BFVsvWxp4ahPlVJYj__94ft7rIVvchb5tyalOjrYFCJoFnSgq-i3ZjU06csI9XnO5klINucD_Qq0vUhO23_Add2HSYoRjab8YiJJR_Eths7Pq6HHd2RSXmwYp5foRnwe0_U75XmesHWDJlJUHYbwCZo0kP9G8g4QbucwU-MSNBkZOO2x2ZtZNexpHd0ThkATbnNlpVG_z2AGNORp_Ve3rlXwrGIXXw",
      e: "AQAB",
    },
    privateJWK: {
      kty: "RSA",
      // unpadded base64 for rawKey.
      n: "09eVwAhT9SPBxdEN-74BBeEANGaVGwqH-YglIc4VV7jfhR2by5ivzVq8NCeQ1_ACDIlTDY8CTMQ5E1c1SEXmo_T7q84XUGXf8U9mx6uRg46sV7fF-hkwJR80BFVsvWxp4ahPlVJYj__94ft7rIVvchb5tyalOjrYFCJoFnSgq-i3ZjU06csI9XnO5klINucD_Qq0vUhO23_Add2HSYoRjab8YiJJR_Eths7Pq6HHd2RSXmwYp5foRnwe0_U75XmesHWDJlJUHYbwCZo0kP9G8g4QbucwU-MSNBkZOO2x2ZtZNexpHd0ThkATbnNlpVG_z2AGNORp_Ve3rlXwrGIXXw",
      e: "AQAB",
      d: "H4xboN2co0VP9kXL71G8lUOM5EDis8Q9u8uqu_4U75t4rjpamVeD1vFMVfgOehokM_m_hKVnkkcmuNqj9L90ObaiRFPM5QxG7YkFpXbHlPAKeoXD1hsqMF0VQg_2wb8DhberInHA_rEA_kaVhHvavQLu7Xez45gf1d_J4I4931vjlCB6cupbLL0H5hHsxbMsX_5nnmAJdL_U3gD-U7ZdQheUPhDBJR2KeGzvnTm3KVKpOnwn-1Cd45MU4-KDdP0FcBVEuBsSrsQHliTaciBgkbyj__BangPj3edDxTkb-fKkEvhkXRjAoJs1ixt8nfSGDce9cM_GqAX9XGb4s2QkAQ",
      dp:
        "mM82RBwzGzi9LAqjGbi-badLtHRRBoH9sfMrJuOtzxRnmwBFccg_lwy-qAhUTqnN9kvD0H1FzXWzoFPFJbyi-AOmumYGpWm_PvzQGldne5CPJ02pYaeg-t1BePsT3OpIq0Am8E2Kjf9polpRJwIjO7Kx8UJKkhg5bISnsy0V8wE",
      dq:
        "ZlM4AvrWIpXwqsH_5Q-6BsLJdbnN_GypFCXoT9VXniXncSBZIWCkgDndBdWkSzyzIN65NiMRBfZaf9yduTFj4kvOPwb3ch3J0OxGJk0Ary4OGSlS1zNwMl93ALGal1FzpWUuiia9L9RraGqXAUr13L7TIIMRobRjpAV-z7M-ruM",
      p: "7VwGt_tJcAFQHrmDw5dM1EBru6fidM45NDv6VVOEbxKuD5Sh2EfAHfm5c6oouA1gZqwvKH0sn_XpB1NsyYyHEQd3sBVdK0zRjTo-E9mRP-1s-LMd5YDXVq6HE339nxpXsmO25slQEF6zBrj1bSNNXBFc7fgDnlq-HIeleMvsY_E",
      q: "5HqMHLzb4IgXhUl4pLz7E4kjY8PH2YGzaQfK805zJMbOXzmlZK0hizKo34Qqd2nB9xos7QgzOYQrNfSWheARwVsSQzAE0vGvw3zHIPP_lTtChBlCTPctQcURjw4dXcnK1oQ-IT321FNOW3EO-YTsyGcypJqJujlZrLbxYjOjQE8",
      qi:
        "OQXzi9gypDnpdHatIi0FaUGP8LSzfVH0AUugURJXs4BTJpvA9y4hcpBQLrcl7H_vq6kbGmvC49V-9I5HNVX_AuxGIXKuLZr5WOxPq8gLTqHV7X5ZJDtWIP_nq2NNgCQQyNNRrxebiWlwGK9GnX_unewT6jopI_oFhwp0Q13rBR0",
    },
  },
  "4096": {
    size: 4096,
    publicJWK: {
      kty: "RSA",
      n: "2qr2TL2c2JmbsN0OLIRnaAB_ZKb1-Gh9H0qb4lrBuDaqkW_eFPwT-JIsvnNJvDT7BLJ57tTMIj56ZMtv6efSSTWSk9MOoW2J1K_iEretZ2cegB_aRX7qQVjnoFsz9U02BKfAIUT0o_K7b9G08d1rrAUohi_SVQhwObodg7BddMbKUmz70QNIS487LN44WUVnn9OgE9atTYUARNukT0DuQb3J-K20ksTuVujXbSelohDmLobqlGoi5sY_548Qs9BtFmQ2nGuEHNB2zdlZ5EvEqbUFVZ2QboG6jXdoos6qcwdgUvAhj1Hz10Ngic_RFqL7bNDoIOzNp66hdA35uxbwuaygZ16ikxoPj7eTYud1hrkyQCgeGw2YhCiKIE6eos_U5dL7WHRD5aSkkzsgXtnF8pVmStsuf0QcdAoC-eeCex0tSTgRw9AtGTz8Yr1tGQD9l_580zAXnE6jmrwRRQ68EEA7vohGov3tnG8pGyg_zcxeADLtPlfTc1tEwmh3SGrioDClioYCipm1JvkweEgP9eMPpEC8SgRU1VNDSVe1SF4uNsH8vA7PHFKfg6juqJEc5ht-l10FYER-Qq6bZXsU2oNcfE5SLDeLTWmxiHmxK00M8ABMFIV5gUkPoMiWcl87O6XwzA2chsIERp7Vb-Vn2O-EELiXzv7lPhc6fTGQ0Nc",
      e: "AQAB",
    },
    privateJWK: {
      kty: "RSA",
      n: "2qr2TL2c2JmbsN0OLIRnaAB_ZKb1-Gh9H0qb4lrBuDaqkW_eFPwT-JIsvnNJvDT7BLJ57tTMIj56ZMtv6efSSTWSk9MOoW2J1K_iEretZ2cegB_aRX7qQVjnoFsz9U02BKfAIUT0o_K7b9G08d1rrAUohi_SVQhwObodg7BddMbKUmz70QNIS487LN44WUVnn9OgE9atTYUARNukT0DuQb3J-K20ksTuVujXbSelohDmLobqlGoi5sY_548Qs9BtFmQ2nGuEHNB2zdlZ5EvEqbUFVZ2QboG6jXdoos6qcwdgUvAhj1Hz10Ngic_RFqL7bNDoIOzNp66hdA35uxbwuaygZ16ikxoPj7eTYud1hrkyQCgeGw2YhCiKIE6eos_U5dL7WHRD5aSkkzsgXtnF8pVmStsuf0QcdAoC-eeCex0tSTgRw9AtGTz8Yr1tGQD9l_580zAXnE6jmrwRRQ68EEA7vohGov3tnG8pGyg_zcxeADLtPlfTc1tEwmh3SGrioDClioYCipm1JvkweEgP9eMPpEC8SgRU1VNDSVe1SF4uNsH8vA7PHFKfg6juqJEc5ht-l10FYER-Qq6bZXsU2oNcfE5SLDeLTWmxiHmxK00M8ABMFIV5gUkPoMiWcl87O6XwzA2chsIERp7Vb-Vn2O-EELiXzv7lPhc6fTGQ0Nc",
      e: "AQAB",
      d: "uXPRXBhcE5-DWabBRKQuhxgU8ype5gTISWefeYP7U96ZHqu_sBByZ5ihdgyU9pgAZGVx4Ep9rnVKnH2lNr2zrP9Qhyqy99nM0aMxmypIWLAuP__DwLj4t99M4sU29c48CAq1egHfccSFjzpNuetOTCA71EJuokt70pm0OmGzgTyvjuR7VTLxd5PMXitBowSn8_cphmnFpT8tkTiuy8CH0R3DU7MOuINomDD1s8-yPBcVAVTPUnwJiauNuzestLQKMLlhT5wn-cAbYk36XRKdgkjSc2AkhHRl4WDqT1nzWYdh_DVIYSLiKSktkPO9ovMrRYiPtozfhl0m9SR9Ll0wXtcnnDlWXc_MSGpw18vmUBSJ4PIhkiFsvLn-db3wUkA8uve-iqqfk0sxlGWughWx03kGmZDmprWbXugCBHfsI4X93w4exznXH_tapxPnmjbhVUQR6p41MvO2lcHWPLwGJgLIoejBHpnn3TmMN0UjFZki7q9B_dJ3fXh0mX9DzAlC0sil1NgCPhMPq02393_giinQquMknrBvgKxGSfGUrDKuflCx611ZZlRM3R7YMX2OIy1g4DyhPzBVjxRMtm8PnIs3m3Hi-O-C_PHF93w9J8Wqd0yIw7SpavDqZXLPC6Cqi8K7MBZyVECXHtRj1bBqT-h_xZmFCDjSU0NqfOdgApE",
      p: "9NrXwq4kY9kBBOwLoFZVQc4kJI_NbKa_W9FLdQdRIbMsZZHXJ3XDUR9vJAcaaR75WwIC7X6N55nVtWTq28Bys9flJ9RrCTfciOntHEphBhYaL5ZTUl-6khYmsOf_psff2VaOOCvHGff5ejuOmBQxkw2E-cv7knRgWFHoLWpku2NJIMuGHt9ks7OAUfIZVYl9YJnw4FYUzhgaxemknjLeZ8XTkGW2zckzF-d95YI9i8zD80Umubsw-YxriSfqFQ0rGHBsbQ8ZOTd_KJju42BWnXIjNDYmjFUqdzVjI4XQ8EGrCEf_8_iwphGyXD7LOJ4fqd97B3bYpoRTPnCgY_SEHQ",
      q: "5J758_NeKr1XPZiLxXohYQQnh0Lb4QtGZ1xzCgjhBQLcIBeTOG_tYjCues9tmLt93LpJfypSJ-SjDLwkR2s069_IByYGpxyeGtV-ulqYhSw1nD2CXKMDGyO5jXDs9tJrS_UhfobXKQH03CRdFugyPkSNmXY-AafFynG7xLr7oYBC05FnhUXPm3VBTPt9K-BpqwYd_h9vkAWeprSPo83UlwcLMupSJY9LaHxhRdz2yi0ZKNwXXHRwcszGjDBvvzUcCYbqWqjzbEvFY6KtH8Jh4LhM46rHaoEOTernJsDF6a6W8Df88RthqTExcwnaQf0O_dlbjSxEIPfbxx8t1EQugw",
      dp:
        "4Y7Hu5tYAnLhMXuQqj9dgqU3PkcKYdCp7xc6f7Ah2P2JJHfYz4z4RD7Ez1eLyNKzulZ8A_PVHUjlSZiRkaYTBAEaJDrV70P6cFWuC6WpA0ZREQ1V7EgrQnANbGILa8QsPbYyhSQu4YlB1IwQq5_OmzyVBtgWA7AZIMMzMsMT0FuB_if-gWohBjmRN-vh0p45VUf6UW568-_YmgDFmMYbg1UFs7s_TwrNenPR0h7MO4CB8hP9vJLoZrooRczzIjljPbwy5bRG9CJfjTJ0vhj9MUT3kR1hHV1HJVGU5iBbfTfBKnvJGSI6-IDM4ZUm-B0R5hbs6s9cfOjhFmACIJIbMQ",
      dq:
        "gT4iPbfyHyVEwWyQb4X4grjvg7bXSKSwG1SXMDAOzV9tg7LwJjKYNy8gJAtJgNNVdsfVLs-E_Epzpoph1AIWO9YZZXkov6Yc9zyEVONMX9S7ReU74hTBd8E9b2lMfMg9ogYk9jtSPTt-6kigW4fOh4cHqZ6_tP3cgfLD3JZ8FDPHE4WaySvLDq49yUBO5dQKyIU_xV6OGhQjOUjP_yEoMmzn9tOittsIHTxbXTxqQ6c1FvU9O6YTv8Jl5_Cl66khfX1I1RG38xvurcHULyUbYgeuZ_Iuo9XreT73h9_owo9RguGT29XH4vcNZmRGf5GIvRb4e5lvtleIZkwJA3u78w",
      qi:
        "JHmVKb1zwW5iRR6RCeexYnh2fmY-3DrPSdM8Dxhr0F8dayi-tlRqEdnG0hvp45n8gLUskWWcB9EXlUJObZGKDfGuxgMa3g_xeLA2vmFQ12MxPsyH4iCNZvsgmGxx7TuOHrnDh5EBVnM4_de63crEJON2sYI8Ozi-xp2OEmAr2seWKq4sxkFni6exLhqb-NE4m9HMKlng1EtQh2rLBFG1VYD3SYYpMLc5fxzqGvSxn3Fa-Xgg-IZPY3ubrcm52KYgmLUGmnYStfVqGSWSdhDXHlNgI5pdAA0FzpyBk3ZX-JsxhwcnneKrYBBweq06kRMGWgvdbdAQ-7wSeGqqj5VPwA",
    },
  },
};

Deno.test(async function testImportRsaJwk() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);

  for (const [_key, jwkData] of Object.entries(jwtRSAKeys)) {
    const { size, publicJWK, privateJWK } = jwkData;
    if (size < 2048) {
      continue;
    }

    // 1. Test import PSS
    for (const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]) {
      const hashMapPSS: Record<string, string> = {
        "SHA-1": "PS1",
        "SHA-256": "PS256",
        "SHA-384": "PS384",
        "SHA-512": "PS512",
      };

      if (size == 1024 && hash == "SHA-512") {
        continue;
      }

      const privateKeyPSS = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapPSS[hash],
          ...privateJWK,
          ext: true,
          "key_ops": ["sign"],
        },
        { name: "RSA-PSS", hash },
        true,
        ["sign"],
      );

      const publicKeyPSS = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapPSS[hash],
          ...publicJWK,
          ext: true,
          "key_ops": ["verify"],
        },
        { name: "RSA-PSS", hash },
        true,
        ["verify"],
      );

      const signaturePSS = await crypto.subtle.sign(
        { name: "RSA-PSS", saltLength: 32 },
        privateKeyPSS,
        new Uint8Array([1, 2, 3, 4]),
      );

      const verifyPSS = await crypto.subtle.verify(
        { name: "RSA-PSS", saltLength: 32 },
        publicKeyPSS,
        signaturePSS,
        new Uint8Array([1, 2, 3, 4]),
      );
      assert(verifyPSS);
    }

    // 2. Test import PKCS1
    for (const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]) {
      const hashMapPKCS1: Record<string, string> = {
        "SHA-1": "RS1",
        "SHA-256": "RS256",
        "SHA-384": "RS384",
        "SHA-512": "RS512",
      };

      if (size == 1024 && hash == "SHA-512") {
        continue;
      }

      const privateKeyPKCS1 = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapPKCS1[hash],
          ...privateJWK,
          ext: true,
          "key_ops": ["sign"],
        },
        { name: "RSASSA-PKCS1-v1_5", hash },
        true,
        ["sign"],
      );

      const publicKeyPKCS1 = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapPKCS1[hash],
          ...publicJWK,
          ext: true,
          "key_ops": ["verify"],
        },
        { name: "RSASSA-PKCS1-v1_5", hash },
        true,
        ["verify"],
      );

      const signaturePKCS1 = await crypto.subtle.sign(
        { name: "RSASSA-PKCS1-v1_5", saltLength: 32 },
        privateKeyPKCS1,
        new Uint8Array([1, 2, 3, 4]),
      );

      const verifyPKCS1 = await crypto.subtle.verify(
        { name: "RSASSA-PKCS1-v1_5", saltLength: 32 },
        publicKeyPKCS1,
        signaturePKCS1,
        new Uint8Array([1, 2, 3, 4]),
      );
      assert(verifyPKCS1);
    }

    // 3. Test import OAEP
    for (
      const { hash, plainText } of hashPlainTextVector
    ) {
      const hashMapOAEP: Record<string, string> = {
        "SHA-1": "RSA-OAEP",
        "SHA-256": "RSA-OAEP-256",
        "SHA-384": "RSA-OAEP-384",
        "SHA-512": "RSA-OAEP-512",
      };

      if (size == 1024 && hash == "SHA-512") {
        continue;
      }

      const encryptAlgorithm = { name: "RSA-OAEP" };

      const privateKeyOAEP = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapOAEP[hash],
          ...privateJWK,
          ext: true,
          "key_ops": ["decrypt"],
        },
        { ...encryptAlgorithm, hash },
        true,
        ["decrypt"],
      );

      const publicKeyOAEP = await crypto.subtle.importKey(
        "jwk",
        {
          alg: hashMapOAEP[hash],
          ...publicJWK,
          ext: true,
          "key_ops": ["encrypt"],
        },
        { ...encryptAlgorithm, hash },
        true,
        ["encrypt"],
      );
      const cipherText = await subtle.encrypt(
        encryptAlgorithm,
        publicKeyOAEP,
        plainText,
      );

      assert(cipherText);
      assert(cipherText.byteLength > 0);
      assertEquals(cipherText.byteLength * 8, size);
      assert(cipherText instanceof ArrayBuffer);

      const decrypted = await subtle.decrypt(
        encryptAlgorithm,
        privateKeyOAEP,
        cipherText,
      );
      assert(decrypted);
      assert(decrypted instanceof ArrayBuffer);
      assertEquals(new Uint8Array(decrypted), plainText);
    }
  }
});

const jwtECKeys = {
  "256": {
    size: 256,
    algo: "ES256",
    publicJWK: {
      kty: "EC",
      crv: "P-256",
      x: "0hCwpvnZ8BKGgFi0P6T0cQGFQ7ugDJJQ35JXwqyuXdE",
      y: "zgN1UtSBRQzjm00QlXAbF1v6s0uObAmeGPHBmDWDYeg",
    },
    privateJWK: {
      kty: "EC",
      crv: "P-256",
      x: "0hCwpvnZ8BKGgFi0P6T0cQGFQ7ugDJJQ35JXwqyuXdE",
      y: "zgN1UtSBRQzjm00QlXAbF1v6s0uObAmeGPHBmDWDYeg",
      d: "E9M6LVq_nPnrsh_4YNSu_m5W53eQ9N7ptAiE69M1ROo",
    },
  },
  "384": {
    size: 384,
    algo: "ES384",
    publicJWK: {
      kty: "EC",
      crv: "P-384",
      x: "IZwU1mYXs27G2IVrOFtzp000T9iude8EZDXdpU47RL1fvevR0I3Wni19wdwhjLQ1",
      y: "vSgTjMd4M3qEL2vWGyQOdCSfJGZ8KlgQp2v8KOAzX4imUB3sAZdtqFr7AIactqzo",
    },
    privateJWK: {
      kty: "EC",
      crv: "P-384",
      x: "IZwU1mYXs27G2IVrOFtzp000T9iude8EZDXdpU47RL1fvevR0I3Wni19wdwhjLQ1",
      y: "vSgTjMd4M3qEL2vWGyQOdCSfJGZ8KlgQp2v8KOAzX4imUB3sAZdtqFr7AIactqzo",
      d: "RTe1mQeE08LSLpao-S-hqkku6HPldqQVguFEGDyYiNEOa560ztSyzEAS5KxeqEBz",
    },
  },
};

type JWK = Record<string, string>;

function equalJwk(expected: JWK, got: JWK): boolean {
  const fields = Object.keys(expected);

  for (let i = 0; i < fields.length; i++) {
    const fieldName = fields[i];

    if (!(fieldName in got)) {
      return false;
    }
    if (expected[fieldName] !== got[fieldName]) {
      return false;
    }
  }

  return true;
}

Deno.test(async function testImportExportEcDsaJwk() {
  const subtle = crypto.subtle;
  assert(subtle);

  for (
    const [_key, keyData] of Object.entries(jwtECKeys)
  ) {
    const { publicJWK, privateJWK, algo } = keyData;

    // 1. Test import EcDsa
    const privateKeyECDSA = await subtle.importKey(
      "jwk",
      {
        alg: algo,
        ...privateJWK,
        ext: true,
        "key_ops": ["sign"],
      },
      { name: "ECDSA", namedCurve: privateJWK.crv },
      true,
      ["sign"],
    );
    const expPrivateKeyJWK = await subtle.exportKey(
      "jwk",
      privateKeyECDSA,
    );
    assert(equalJwk(privateJWK, expPrivateKeyJWK as JWK));

    const publicKeyECDSA = await subtle.importKey(
      "jwk",
      {
        alg: algo,
        ...publicJWK,
        ext: true,
        "key_ops": ["verify"],
      },
      { name: "ECDSA", namedCurve: publicJWK.crv },
      true,
      ["verify"],
    );

    const expPublicKeyJWK = await subtle.exportKey(
      "jwk",
      publicKeyECDSA,
    );

    assert(equalJwk(publicJWK, expPublicKeyJWK as JWK));

    const signatureECDSA = await subtle.sign(
      { name: "ECDSA", hash: `SHA-${keyData.size}` },
      privateKeyECDSA,
      new Uint8Array([1, 2, 3, 4]),
    );

    const verifyECDSA = await subtle.verify(
      { name: "ECDSA", hash: `SHA-${keyData.size}` },
      publicKeyECDSA,
      signatureECDSA,
      new Uint8Array([1, 2, 3, 4]),
    );
    assert(verifyECDSA);
  }
});

Deno.test(async function testEcdsaCrossHashAlgorithms() {
  // Ensure that we can sign and verify with hash algorithms that
  // don't match the curve's nominal size. For example, sign using
  // P-384 with a SHA-256 digest and verify using the same params.
  const subtle = crypto.subtle;
  assert(subtle);
  const ec384 = jwtECKeys["384"];
  const data = new Uint8Array([5, 6, 7, 8]);
  const privateKey = await subtle.importKey(
    "jwk",
    {
      alg: ec384.algo,
      ...ec384.privateJWK,
      ext: true,
      "key_ops": ["sign"],
    },
    { name: "ECDSA", namedCurve: ec384.privateJWK.crv },
    true,
    ["sign"],
  );
  const publicKey = await subtle.importKey(
    "jwk",
    {
      alg: ec384.algo,
      ...ec384.publicJWK,
      ext: true,
      "key_ops": ["verify"],
    },
    { name: "ECDSA", namedCurve: ec384.publicJWK.crv },
    true,
    ["verify"],
  );
  // Use SHA-256 instead of SHA-384 with P-384 keys.
  const signature = await subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    privateKey,
    data,
  );
  const verified = await subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    publicKey,
    signature,
    data,
  );
  assert(verified);
});

Deno.test(async function testImportEcDhJwk() {
  const subtle = crypto.subtle;
  assert(subtle);

  for (
    const [_key, jwkData] of Object.entries(jwtECKeys)
  ) {
    const { size, publicJWK, privateJWK } = jwkData;

    // 1. Test import EcDsa
    const privateKeyECDH = await subtle.importKey(
      "jwk",
      {
        ...privateJWK,
        ext: true,
        "key_ops": ["deriveBits"],
      },
      { name: "ECDH", namedCurve: privateJWK.crv },
      true,
      ["deriveBits"],
    );

    const expPrivateKeyJWK = await subtle.exportKey(
      "jwk",
      privateKeyECDH,
    );
    assert(equalJwk(privateJWK, expPrivateKeyJWK as JWK));

    const publicKeyECDH = await subtle.importKey(
      "jwk",
      {
        ...publicJWK,
        ext: true,
        "key_ops": [],
      },
      { name: "ECDH", namedCurve: publicJWK.crv },
      true,
      [],
    );
    const expPublicKeyJWK = await subtle.exportKey(
      "jwk",
      publicKeyECDH,
    );
    assert(equalJwk(publicJWK, expPublicKeyJWK as JWK));

    const derivedKey = await subtle.deriveBits(
      {
        name: "ECDH",
        public: publicKeyECDH,
      },
      privateKeyECDH,
      size,
    );

    assert(derivedKey instanceof ArrayBuffer);
    assertEquals(derivedKey.byteLength, size / 8);
  }
});

const ecTestKeys = [
  {
    size: 256,
    namedCurve: "P-256",
    signatureLength: 64,
    // deno-fmt-ignore
    raw: new Uint8Array([
      4, 210, 16, 176, 166, 249, 217, 240, 18, 134, 128, 88, 180, 63, 164, 244,
      113, 1, 133, 67, 187, 160, 12, 146, 80, 223, 146, 87, 194, 172, 174, 93,
      209, 206, 3, 117, 82, 212, 129, 69, 12, 227, 155, 77, 16, 149, 112, 27,
      23, 91, 250, 179, 75, 142, 108, 9, 158, 24, 241, 193, 152, 53, 131, 97,
      232,
    ]),
    // deno-fmt-ignore
    spki: new Uint8Array([
      48, 89, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206,
      61, 3, 1, 7, 3, 66, 0, 4, 210, 16, 176, 166, 249, 217, 240, 18, 134, 128,
      88, 180, 63, 164, 244, 113, 1, 133, 67, 187, 160, 12, 146, 80, 223, 146,
      87, 194, 172, 174, 93, 209, 206, 3, 117, 82, 212, 129, 69, 12, 227, 155,
      77, 16, 149, 112, 27, 23, 91, 250, 179, 75, 142, 108, 9, 158, 24, 241,
      193, 152, 53, 131, 97, 232,
    ]),
    // deno-fmt-ignore
    pkcs8: new Uint8Array([
      48, 129, 135, 2, 1, 0, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42,
      134, 72, 206, 61, 3, 1, 7, 4, 109, 48, 107, 2, 1, 1, 4, 32, 19, 211, 58,
      45, 90, 191, 156, 249, 235, 178, 31, 248, 96, 212, 174, 254, 110, 86, 231,
      119, 144, 244, 222, 233, 180, 8, 132, 235, 211, 53, 68, 234, 161, 68, 3,
      66, 0, 4, 210, 16, 176, 166, 249, 217, 240, 18, 134, 128, 88, 180, 63,
      164, 244, 113, 1, 133, 67, 187, 160, 12, 146, 80, 223, 146, 87, 194, 172,
      174, 93, 209, 206, 3, 117, 82, 212, 129, 69, 12, 227, 155, 77, 16, 149,
      112, 27, 23, 91, 250, 179, 75, 142, 108, 9, 158, 24, 241, 193, 152, 53,
      131, 97, 232,
    ]),
  },
  {
    size: 384,
    namedCurve: "P-384",
    signatureLength: 96,
    // deno-fmt-ignore
    raw: new Uint8Array([
      4, 118, 64, 176, 165, 100, 177, 112, 49, 254, 58, 53, 158, 63, 73, 200,
      148, 248, 242, 216, 186, 80, 92, 160, 53, 64, 232, 157, 19, 1, 12, 226,
      115, 51, 42, 143, 98, 206, 55, 220, 108, 78, 24, 71, 157, 21, 120, 126,
      104, 157, 86, 48, 226, 110, 96, 52, 48, 77, 170, 9, 231, 159, 26, 165,
      200, 26, 164, 99, 46, 227, 169, 105, 172, 225, 60, 102, 141, 145, 139,
      165, 47, 72, 53, 17, 17, 246, 161, 220, 26, 21, 23, 219, 1, 107, 185,
      163, 215,
    ]),
    // deno-fmt-ignore
    spki: new Uint8Array([
      48, 118, 48, 16, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 5, 43, 129, 4, 0,
      34, 3, 98, 0, 4, 118, 64, 176, 165, 100, 177, 112, 49, 254, 58, 53, 158,
      63, 73, 200, 148, 248, 242, 216, 186, 80, 92, 160, 53, 64, 232, 157, 19,
      1, 12, 226, 115, 51, 42, 143, 98, 206, 55, 220, 108, 78, 24, 71, 157, 21,
      120, 126, 104, 157, 86, 48, 226, 110, 96, 52, 48, 77, 170, 9, 231, 159,
      26, 165, 200, 26, 164, 99, 46, 227, 169, 105, 172, 225, 60, 102, 141,
      145, 139, 165, 47, 72, 53, 17, 17, 246, 161, 220, 26, 21, 23, 219, 1,
      107, 185, 163, 215,
    ]),
    // deno-fmt-ignore
    pkcs8: new Uint8Array([
      48, 129, 182, 2, 1, 0, 48, 16, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 5, 43,
      129, 4, 0, 34, 4, 129, 158, 48, 129, 155, 2, 1, 1, 4, 48, 202, 7, 195,
      169, 124, 170, 81, 169, 253, 127, 56, 28, 98, 90, 255, 165, 72, 142, 133,
      138, 237, 200, 176, 92, 179, 192, 83, 28, 47, 118, 157, 152, 47, 65, 133,
      140, 50, 83, 182, 191, 224, 96, 216, 179, 59, 150, 15, 233, 161, 100, 3,
      98, 0, 4, 118, 64, 176, 165, 100, 177, 112, 49, 254, 58, 53, 158, 63, 73,
      200, 148, 248, 242, 216, 186, 80, 92, 160, 53, 64, 232, 157, 19, 1, 12,
      226, 115, 51, 42, 143, 98, 206, 55, 220, 108, 78, 24, 71, 157, 21, 120,
      126, 104, 157, 86, 48, 226, 110, 96, 52, 48, 77, 170, 9, 231, 159, 26,
      165, 200, 26, 164, 99, 46, 227, 169, 105, 172, 225, 60, 102, 141, 145,
      139, 165, 47, 72, 53, 17, 17, 246, 161, 220, 26, 21, 23, 219, 1, 107,
      185, 163, 215,
    ]),
  },
];

Deno.test(async function testImportEcSpkiPkcs8() {
  const subtle = globalThis.crypto.subtle;
  assert(subtle);

  for (
    const { namedCurve, raw, spki, pkcs8 } of ecTestKeys
  ) {
    const rawPublicKeyECDSA = await subtle.importKey(
      "raw",
      raw,
      { name: "ECDSA", namedCurve },
      true,
      ["verify"],
    );

    const expPublicKeyRaw = await subtle.exportKey(
      "raw",
      rawPublicKeyECDSA,
    );

    assertEquals(new Uint8Array(expPublicKeyRaw), raw);

    const privateKeyECDSA = await subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "ECDSA", namedCurve },
      true,
      ["sign"],
    );

    const expPrivateKeyPKCS8 = await subtle.exportKey(
      "pkcs8",
      privateKeyECDSA,
    );

    assertEquals(new Uint8Array(expPrivateKeyPKCS8), pkcs8);

    const expPrivateKeyJWK = await subtle.exportKey(
      "jwk",
      privateKeyECDSA,
    );

    assertEquals(expPrivateKeyJWK.crv, namedCurve);

    const publicKeyECDSA = await subtle.importKey(
      "spki",
      spki,
      { name: "ECDSA", namedCurve },
      true,
      ["verify"],
    );

    const expPublicKeySPKI = await subtle.exportKey(
      "spki",
      publicKeyECDSA,
    );

    assertEquals(new Uint8Array(expPublicKeySPKI), spki);

    const expPublicKeyJWK = await subtle.exportKey(
      "jwk",
      publicKeyECDSA,
    );

    assertEquals(expPublicKeyJWK.crv, namedCurve);

    for (
      const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]
    ) {
      if (
        (hash == "SHA-256" && namedCurve == "P-256") ||
        (hash == "SHA-384" && namedCurve == "P-384") ||
        (hash == "SHA-512" && namedCurve == "P-521")
      ) {
        const signatureECDSA = await subtle.sign(
          { name: "ECDSA", hash },
          privateKeyECDSA,
          new Uint8Array([1, 2, 3, 4]),
        );

        const verifyECDSA = await subtle.verify(
          { name: "ECDSA", hash },
          publicKeyECDSA,
          signatureECDSA,
          new Uint8Array([1, 2, 3, 4]),
        );
        assert(verifyECDSA);
      }
    }
  }
});

Deno.test(async function testAesGcmEncrypt() {
  const key = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    { name: "AES-GCM", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );

  const nonces = [{
    iv: new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
    ciphertext: new Uint8Array([
      50,
      223,
      112,
      178,
      166,
      156,
      255,
      110,
      125,
      138,
      95,
      141,
      82,
      47,
      14,
      164,
      134,
      247,
      22,
    ]),
  }, {
    iv: new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
    ciphertext: new Uint8Array([
      210,
      101,
      81,
      216,
      151,
      9,
      192,
      197,
      62,
      254,
      28,
      132,
      89,
      106,
      40,
      29,
      175,
      232,
      201,
    ]),
  }];
  for (const { iv, ciphertext: fixture } of nonces) {
    const data = new Uint8Array([1, 2, 3]);

    const cipherText = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      key,
      data,
    );

    assert(cipherText instanceof ArrayBuffer);
    assertEquals(cipherText.byteLength, 19);
    assertEquals(
      new Uint8Array(cipherText),
      fixture,
    );

    const plainText = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv },
      key,
      cipherText,
    );
    assert(plainText instanceof ArrayBuffer);
    assertEquals(plainText.byteLength, 3);
    assertEquals(new Uint8Array(plainText), data);
  }
});

async function roundTripSecretJwk(
  jwk: JsonWebKey,
  algId: AlgorithmIdentifier | HmacImportParams,
  ops: KeyUsage[],
  validateKeys: (
    key: CryptoKey,
    originalJwk: JsonWebKey,
    exportedJwk: JsonWebKey,
  ) => void,
) {
  const key = await crypto.subtle.importKey(
    "jwk",
    jwk,
    algId,
    true,
    ops,
  );

  assert(key instanceof CryptoKey);
  assertEquals(key.type, "secret");

  const exportedKey = await crypto.subtle.exportKey("jwk", key);

  validateKeys(key, jwk, exportedKey);
}

Deno.test(async function testSecretJwkBase64Url() {
  // Test 16bits with "overflow" in 3rd pos of 'quartet', no padding
  const keyData = `{
      "kty": "oct",
      "k": "xxx",
      "alg": "HS512",
      "key_ops": ["sign", "verify"],
      "ext": true
    }`;

  await roundTripSecretJwk(
    JSON.parse(keyData),
    { name: "HMAC", hash: "SHA-512" },
    ["sign", "verify"],
    (key, _orig, exp) => {
      assertEquals((key.algorithm as HmacKeyAlgorithm).length, 16);

      assertEquals(exp.k, "xxw");
    },
  );

  // HMAC 128bits with base64url characters (-_)
  await roundTripSecretJwk(
    {
      kty: "oct",
      k: "HnZXRyDKn-_G5Fx4JWR1YA",
      alg: "HS256",
      "key_ops": ["sign", "verify"],
      ext: true,
    },
    { name: "HMAC", hash: "SHA-256" },
    ["sign", "verify"],
    (key, orig, exp) => {
      assertEquals((key.algorithm as HmacKeyAlgorithm).length, 128);

      assertEquals(orig.k, exp.k);
    },
  );

  // HMAC 104bits/(12+1) bytes with base64url characters (-_), padding and overflow in 2rd pos of "quartet"
  await roundTripSecretJwk(
    {
      kty: "oct",
      k: "a-_AlFa-2-OmEGa_-z==",
      alg: "HS384",
      "key_ops": ["sign", "verify"],
      ext: true,
    },
    { name: "HMAC", hash: "SHA-384" },
    ["sign", "verify"],
    (key, _orig, exp) => {
      assertEquals((key.algorithm as HmacKeyAlgorithm).length, 104);

      assertEquals("a-_AlFa-2-OmEGa_-w", exp.k);
    },
  );

  // AES-CBC 128bits with base64url characters (-_) no padding
  await roundTripSecretJwk(
    {
      kty: "oct",
      k: "_u3K_gEjRWf-7cr-ASNFZw",
      alg: "A128CBC",
      "key_ops": ["encrypt", "decrypt"],
      ext: true,
    },
    { name: "AES-CBC" },
    ["encrypt", "decrypt"],
    (_key, orig, exp) => {
      assertEquals(orig.k, exp.k);
    },
  );

  // AES-CBC 128bits of '1' with padding chars
  await roundTripSecretJwk(
    {
      kty: "oct",
      k: "_____________________w==",
      alg: "A128CBC",
      "key_ops": ["encrypt", "decrypt"],
      ext: true,
    },
    { name: "AES-CBC" },
    ["encrypt", "decrypt"],
    (_key, _orig, exp) => {
      assertEquals(exp.k, "_____________________w");
    },
  );
});

Deno.test(async function testAESWrapKey() {
  const key = await crypto.subtle.generateKey(
    {
      name: "AES-KW",
      length: 128,
    },
    true,
    ["wrapKey", "unwrapKey"],
  );

  const hmacKey = await crypto.subtle.generateKey(
    {
      name: "HMAC",
      hash: "SHA-256",
      length: 128,
    },
    true,
    ["sign"],
  );

  //round-trip
  // wrap-unwrap-export compare
  const wrappedKey = await crypto.subtle.wrapKey(
    "raw",
    hmacKey,
    key,
    {
      name: "AES-KW",
    },
  );

  assert(wrappedKey instanceof ArrayBuffer);
  assertEquals(wrappedKey.byteLength, 16 + 8); // 8 = 'auth tag'

  const unwrappedKey = await crypto.subtle.unwrapKey(
    "raw",
    wrappedKey,
    key,
    {
      name: "AES-KW",
    },
    {
      name: "HMAC",
      hash: "SHA-256",
    },
    true,
    ["sign"],
  );

  assert(unwrappedKey instanceof CryptoKey);
  assertEquals((unwrappedKey.algorithm as HmacKeyAlgorithm).length, 128);

  const hmacKeyBytes = await crypto.subtle.exportKey("raw", hmacKey);
  const unwrappedKeyBytes = await crypto.subtle.exportKey("raw", unwrappedKey);

  assertEquals(new Uint8Array(hmacKeyBytes), new Uint8Array(unwrappedKeyBytes));
});

// https://github.com/denoland/deno/issues/13534
Deno.test(async function testAesGcmTagLength() {
  const key = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(32),
    "AES-GCM",
    false,
    ["encrypt", "decrypt"],
  );

  const iv = crypto.getRandomValues(new Uint8Array(12));

  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, tagLength: 96 },
    key,
    new Uint8Array(32),
  );
  assertEquals(encrypted.byteLength, 32 + 12);

  // (Ende only.) Upstream Deno rejects any tag shorter than 128 bits on
  // decrypt; Ende verifies the truncated tag.
  const decrypted = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv, tagLength: 96 },
    key,
    encrypted,
  );
  assertEquals(new Uint8Array(decrypted), new Uint8Array(32));
});

// McGrew & Viega, "The Galois/Counter Mode of Operation (GCM)", Test Cases
// 4-6 (AES-128): the same key, plaintext and AAD under a 96-bit, 64-bit and
// 480-bit IV. Cross-checked against OpenSSL 3 (Node.js `createCipheriv`).
const gcmSpecKey = "feffe9928665731c6d6a8f9467308308";
const gcmSpecPlaintext =
  "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72" +
  "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39";
const gcmSpecAad = "feedfacedeadbeeffeedfacedeadbeefabaddad2";
const gcmSpecVectors = [
  {
    iv: "cafebabefacedbaddecaf888",
    ciphertext:
      "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e" +
      "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091",
    tag: "5bc94fbc3221a5db94fae95ae7121a47",
  },
  {
    iv: "cafebabefacedbad",
    ciphertext:
      "61353b4c2806934a777ff51fa22a4755699b2a714fcdc6f83766e5f97b6c7423" +
      "73806900e49f24b22b097544d4896b424989b5e1ebac0f07c23f4598",
    tag: "3612d2e79e3b0785561be14aaca2fccb",
  },
  {
    iv: "9313225df88406e555909c5aff5269aa6a7a9538534f7da1e4c303d2a318a728" +
      "c3c0c95156809539fcf0e2429a6b525416aedbf5a0de6a57a637b39b",
    ciphertext:
      "8ce24998625615b603a033aca13fb894be9112a5c3a211a8ba262a3cca7e2ca7" +
      "01e4a9a4fba43c90ccdcb281d48c7c6fd62875d2aca417034c34aee5",
    tag: "619cc5aefffe0bfa462af43c1699d050",
  },
];

function concatBytes(a: Uint8Array, b: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(a.length + b.length);
  out.set(a);
  out.set(b, a.length);
  return out;
}

async function importGcmSpecKey(): Promise<CryptoKey> {
  return await crypto.subtle.importKey(
    "raw",
    decodeHex(gcmSpecKey),
    "AES-GCM",
    false,
    ["encrypt", "decrypt"],
  );
}

// (Ende only.) Upstream Deno supports only 96- and 128-bit IVs; any other
// length uses GHASH to derive the pre-counter block (NIST SP 800-38D 7.1).
Deno.test(async function aesGcmKnownAnswerAnyIvLength() {
  const key = await importGcmSpecKey();
  const plaintext = decodeHex(gcmSpecPlaintext);
  for (const vector of gcmSpecVectors) {
    for (const tagLength of [128, 120, 112, 104, 96]) {
      const params = {
        name: "AES-GCM",
        iv: decodeHex(vector.iv),
        additionalData: decodeHex(gcmSpecAad),
        tagLength,
      };
      const expected = concatBytes(
        decodeHex(vector.ciphertext),
        decodeHex(vector.tag).subarray(0, tagLength / 8),
      );
      const encrypted = await crypto.subtle.encrypt(params, key, plaintext);
      assertEquals(new Uint8Array(encrypted), expected);
      const decrypted = await crypto.subtle.decrypt(params, key, expected);
      assertEquals(new Uint8Array(decrypted), plaintext);
    }
  }
});

Deno.test(async function aesGcmRejectsAlteredTruncatedTag() {
  const key = await importGcmSpecKey();
  for (const vector of gcmSpecVectors) {
    for (const tagLength of [128, 96]) {
      const data = concatBytes(
        decodeHex(vector.ciphertext),
        decodeHex(vector.tag).subarray(0, tagLength / 8),
      );
      data[data.length - 1] ^= 1;
      const err = await assertRejects(
        () =>
          crypto.subtle.decrypt(
            {
              name: "AES-GCM",
              iv: decodeHex(vector.iv),
              additionalData: decodeHex(gcmSpecAad),
              tagLength,
            },
            key,
            data,
          ),
        DOMException,
      );
      assertEquals(err.name, "OperationError");
    }
  }
});

// (Ende only.) WebCrypto allows 32- and 64-bit GCM tags; Ende follows NIST
// SP 800-38D 5.2.1.2 and Appendix C, which reserve them for applications
// that bound the input length and the number of failed tag checks.
Deno.test(async function aesGcmRejectsShortAndInvalidTagLengths() {
  const key = await importGcmSpecKey();
  const iv = decodeHex(gcmSpecVectors[0].iv);
  for (const tagLength of [32, 64, 0, 17, 136]) {
    const params = { name: "AES-GCM", iv, tagLength };
    const encryptErr = await assertRejects(
      () => crypto.subtle.encrypt(params, key, new Uint8Array(16)),
      DOMException,
    );
    assertEquals(encryptErr.name, "OperationError");
    const decryptErr = await assertRejects(
      () => crypto.subtle.decrypt(params, key, new Uint8Array(32)),
      DOMException,
    );
    assertEquals(decryptErr.name, "OperationError");
  }
});

// NIST SP 800-38D 5.2.1.1 requires 1 <= len(IV).
Deno.test(async function aesGcmRejectsEmptyIv() {
  const key = await importGcmSpecKey();
  const params = { name: "AES-GCM", iv: new Uint8Array(0) };
  const encryptErr = await assertRejects(
    () => crypto.subtle.encrypt(params, key, new Uint8Array(16)),
    DOMException,
  );
  assertEquals(encryptErr.name, "OperationError");
  const decryptErr = await assertRejects(
    () => crypto.subtle.decrypt(params, key, new Uint8Array(32)),
    DOMException,
  );
  assertEquals(decryptErr.name, "OperationError");
});

Deno.test(async function aesGcmWrapKeyAnyIvAndTagLength() {
  const wrappingKey = await crypto.subtle.importKey(
    "raw",
    decodeHex(gcmSpecKey),
    "AES-GCM",
    false,
    ["wrapKey", "unwrapKey"],
  );
  const keyBytes = decodeHex("000102030405060708090a0b0c0d0e0f");
  const key = await crypto.subtle.importKey(
    "raw",
    keyBytes,
    "AES-CBC",
    true,
    ["encrypt"],
  );
  const params = {
    name: "AES-GCM",
    iv: decodeHex("cafebabefacedbad"),
    tagLength: 112,
  };
  // OpenSSL 3 (Node.js `createCipheriv`) with the same key, IV and tag size.
  const expected = decodeHex(
    "b8050b6ad48793a8da2ff6d101d26fc0e18442d908307afc033a354f6235",
  );
  const wrapped = await crypto.subtle.wrapKey("raw", key, wrappingKey, params);
  assertEquals(new Uint8Array(wrapped), expected);
  const unwrapped = await crypto.subtle.unwrapKey(
    "raw",
    expected,
    wrappingKey,
    params,
    "AES-CBC",
    true,
    ["encrypt"],
  );
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("raw", unwrapped)),
    keyBytes,
  );
});

Deno.test(async function ecPrivateKeyMaterialExportSpki() {
  // `generateKey` generates a key pair internally stored as "private" key.
  const keys = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );

  assert(keys.privateKey instanceof CryptoKey);
  assert(keys.publicKey instanceof CryptoKey);

  // `exportKey` should be able to perform necessary conversion to export spki.
  const spki = await crypto.subtle.exportKey("spki", keys.publicKey);
  assert(spki instanceof ArrayBuffer);
});

// https://github.com/denoland/deno/issues/13911
Deno.test(async function importJwkWithUse() {
  const jwk = {
    "kty": "EC",
    "use": "sig",
    "crv": "P-256",
    "x": "FWZ9rSkLt6Dx9E3pxLybhdM6xgR5obGsj5_pqmnz5J4",
    "y": "_n8G69C-A2Xl4xUW2lF0i8ZGZnk_KPYrhv4GbTGu5G4",
  };

  const algorithm = { name: "ECDSA", namedCurve: "P-256" };

  const key = await crypto.subtle.importKey(
    "jwk",
    jwk,
    algorithm,
    true,
    ["verify"],
  );

  assert(key instanceof CryptoKey);
});

// https://github.com/denoland/deno/issues/14215
Deno.test(async function exportKeyNotExtractable() {
  const key = await crypto.subtle.generateKey(
    {
      name: "HMAC",
      hash: "SHA-512",
    },
    false,
    ["sign", "verify"],
  );

  assert(key);
  assertEquals(key.extractable, false);

  await assertRejects(async () => {
    // Should fail
    await crypto.subtle.exportKey("raw", key);
  }, DOMException);
});

// https://github.com/denoland/deno/issues/15126
Deno.test(async function testImportLeadingZeroesKey() {
  const alg = { name: "ECDSA", namedCurve: "P-256" };

  const jwk = {
    kty: "EC",
    crv: "P-256",
    alg: "ES256",
    x: "EvidcdFB1xC6tgfakqZsU9aIURxAJkcX62zHe1Nt6xU",
    y: "AHsk6BioGM7MZWeXOE_49AGmtuaXFT3Ill3DYtz9uYg",
    d: "WDeYo4o1heCF9l_2VIaClRyIeO16zsMlN8UG6Le9dU8",
    "key_ops": ["sign"],
    ext: true,
  };

  const key = await crypto.subtle.importKey(
    "jwk",
    jwk,
    alg,
    true,
    ["sign"],
  );

  assert(key instanceof CryptoKey);
  assertEquals(key.type, "private");
});

// https://github.com/denoland/deno/issues/15523
Deno.test(async function testECspkiRoundTrip() {
  const alg = { name: "ECDH", namedCurve: "P-256" };
  const { publicKey } = await crypto.subtle.generateKey(alg, true, [
    "deriveBits",
  ]);
  const spki = await crypto.subtle.exportKey("spki", publicKey);
  await crypto.subtle.importKey("spki", spki, alg, true, []);
});

// https://github.com/denoland/deno/issues/37031
Deno.test(async function testImportEcPublicKeyNotOnCurve() {
  for (const namedCurve of ["P-256", "P-384", "P-521"]) {
    for (const name of ["ECDH", "ECDSA"]) {
      const alg = { name, namedCurve };
      const usages: KeyUsage[] = name === "ECDH" ? [] : ["verify"];
      const { publicKey } = await crypto.subtle.generateKey(
        alg,
        true,
        name === "ECDH" ? ["deriveBits"] : ["sign", "verify"],
      );

      // Flipping the last byte of the y coordinate moves the point off the
      // curve.
      const raw = new Uint8Array(
        await crypto.subtle.exportKey("raw", publicKey),
      );
      raw[raw.length - 1] ^= 1;
      await assertRejects(
        () => crypto.subtle.importKey("raw", raw, alg, true, usages),
        DOMException,
      );

      const spki = new Uint8Array(
        await crypto.subtle.exportKey("spki", publicKey),
      );
      spki[spki.length - 1] ^= 1;
      await assertRejects(
        () => crypto.subtle.importKey("spki", spki, alg, true, usages),
        DOMException,
      );

      const jwk = await crypto.subtle.exportKey("jwk", publicKey);
      const y = Uint8Array.from(
        atob(jwk.y!.replace(/-/g, "+").replace(/_/g, "/")),
        (c) => c.charCodeAt(0),
      );
      y[y.length - 1] ^= 1;
      jwk.y = btoa(String.fromCharCode(...y))
        .replace(/\+/g, "-")
        .replace(/\//g, "_")
        .replace(/=+$/, "");
      await assertRejects(
        () => crypto.subtle.importKey("jwk", jwk, alg, true, usages),
        DOMException,
        "invalid",
      );
    }
  }
});

// https://github.com/denoland/deno/issues/34044
Deno.test(async function p521CompressedSpkiExportsUncompressed() {
  // deno-fmt-ignore
  const compressedSpki = new Uint8Array([
    48, 88, 48, 16, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 5, 43, 129, 4, 0, 35, 3, 68, 0, 3, 1, 86, 244, 121, 248, 223, 30, 32, 167, 255, 192, 76, 228, 32, 195, 225, 84, 174, 37, 25, 150, 190, 228, 47, 3, 75, 132, 212, 27, 116, 63, 52, 228, 95, 49, 27, 129, 58, 156, 222, 200, 205, 165, 155, 187, 189, 49, 212, 96, 179, 41, 37, 33, 231, 193, 183, 34, 229, 102, 124, 3, 219, 47, 174, 117, 63,
  ]);

  const key = await crypto.subtle.importKey(
    "spki",
    compressedSpki,
    { name: "ECDSA", namedCurve: "P-521" },
    true,
    ["verify"],
  );
  const exported = new Uint8Array(await crypto.subtle.exportKey("spki", key));

  // deno-fmt-ignore
  const expected = new Uint8Array([
    48, 129, 155, 48, 16, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 5, 43, 129, 4, 0, 35, 3, 129, 134, 0, 4, 1, 86, 244, 121, 248, 223, 30, 32, 167, 255, 192, 76, 228, 32, 195, 225, 84, 174, 37, 25, 150, 190, 228, 47, 3, 75, 132, 212, 27, 116, 63, 52, 228, 95, 49, 27, 129, 58, 156, 222, 200, 205, 165, 155, 187, 189, 49, 212, 96, 179, 41, 37, 33, 231, 193, 183, 34, 229, 102, 124, 3, 219, 47, 174, 117, 63, 1, 80, 23, 54, 207, 226, 71, 57, 67, 32, 216, 228, 175, 194, 253, 57, 181, 169, 51, 16, 97, 184, 30, 34, 65, 40, 43, 158, 23, 137, 24, 34, 181, 183, 158, 5, 47, 69, 151, 181, 150, 67, 253, 57, 55, 156, 81, 189, 81, 37, 196, 244, 139, 195, 240, 37, 206, 60, 211, 105, 83, 40, 108, 203, 56, 251,
  ]);
  assertEquals(exported, expected);
});

Deno.test(async function testHmacJwkImport() {
  await crypto.subtle.importKey(
    "jwk",
    {
      kty: "oct",
      use: "sig",
      alg: "HS256",
      k: "hJtXIZ2uSN5kbQfbtTNWbpdmhkV8FJG-Onbc6mxCcYg",
    },
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"],
  );
});

Deno.test(async function p521Import() {
  const jwk = {
    "crv": "P-521",
    "ext": true,
    "key_ops": [
      "verify",
    ],
    "kty": "EC",
    "x":
      "AXkSI8nfkc6bu3fifXGuKKbu08g5LKPfxUNQJJYzzPgmN8XLDzx0C9Sdeejl1XoWGrheKPHl0k4tUmHw0cdInpfj",
    "y":
      "AT4vjsO0bzVRlN3Wthv9DewncDXS2tlTob5QojV8WX1GzOAikRfWFEP3nspoSv88U447acZAsk5IvgGJuVjgMDlx",
  };
  const algorithm = { name: "ECDSA", namedCurve: "P-521" };

  const key = await crypto.subtle.importKey(
    "jwk",
    jwk,
    algorithm,
    true,
    ["verify"],
  );

  assert(key instanceof CryptoKey);
});

Deno.test(async function p521Generate() {
  const algorithm = { name: "ECDSA", namedCurve: "P-521" };

  const key = await crypto.subtle.generateKey(
    algorithm,
    true,
    ["sign", "verify"],
  );

  assert(key.privateKey instanceof CryptoKey);
  assert(key.publicKey instanceof CryptoKey);
});

Deno.test(async function x25519SharedSecret() {
  const alicesKeyPair = await crypto.subtle.generateKey(
    {
      name: "X25519",
    },
    false,
    ["deriveBits"],
  );

  const bobsKeyPair = await crypto.subtle.generateKey(
    {
      name: "X25519",
    },
    false,
    ["deriveBits"],
  );

  const sharedSecret1 = await crypto.subtle.deriveBits(
    {
      name: "X25519",
      public: bobsKeyPair.publicKey,
    },
    alicesKeyPair.privateKey,
    128,
  );

  const sharedSecret2 = await crypto.subtle.deriveBits(
    {
      name: "X25519",
      public: alicesKeyPair.publicKey,
    },
    bobsKeyPair.privateKey,
    128,
  );

  assertEquals(sharedSecret1.byteLength, sharedSecret2.byteLength);
  assertEquals(sharedSecret1.byteLength, 16);
  assertEquals(new Uint8Array(sharedSecret1), new Uint8Array(sharedSecret2));
});

// https://github.com/denoland/deno/issues/26870
Deno.test(async function jwkKeyOpsValidation() {
  const { privateKey } = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      hash: { name: "SHA-256" },
      publicExponent: new Uint8Array([1, 0, 1]),
      modulusLength: 2048,
    },
    true,
    ["sign", "verify"],
  );

  // https://github.com/node-opcua/node-opcua-crypto/blob/a2a1b8a4d416fe176cd1a38796c4b13f938cd01c/packages/node-opcua-crypto/source/x509/_build_public_key.ts#L30-L49
  const jwk = await crypto.subtle.exportKey("jwk", privateKey);
  delete jwk.d;
  delete jwk.dp;
  delete jwk.dq;
  delete jwk.q;
  delete jwk.qi;
  jwk.key_ops = [
    "encrypt",
    "sign",
  ];

  const publicKey = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "RSASSA-PKCS1-v1_5", hash: { name: "SHA-256" } },
    true,
    [],
  );

  assert(publicKey);
});

// https://github.com/denoland/deno/issues/26431
Deno.test(async function p521ExportJwkPrivateKeyRoundTrip() {
  const keyPair = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-521" },
    true,
    ["sign", "verify"],
  );

  const jwk = await crypto.subtle.exportKey("jwk", keyPair.privateKey);
  assertEquals(jwk.kty, "EC");
  assertEquals(jwk.crv, "P-521");
  assert(jwk.x);
  assert(jwk.y);
  assert(jwk.d);

  const imported = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "ECDSA", namedCurve: "P-521" },
    true,
    ["sign"],
  );
  assertEquals(imported.type, "private");

  const reExported = await crypto.subtle.exportKey("jwk", imported);
  assertEquals(reExported.x, jwk.x);
  assertEquals(reExported.y, jwk.y);
  assertEquals(reExported.d, jwk.d);
});

Deno.test(async function x25519ExportJwk() {
  const keyPair = await crypto.subtle.generateKey(
    {
      name: "X25519",
    },
    true,
    ["deriveBits"],
  );

  const jwk = await crypto.subtle.exportKey("jwk", keyPair.privateKey);

  assertEquals(jwk.kty, "OKP");
  assertEquals(jwk.crv, "X25519");
  assert(jwk.d);
  assert(jwk.x);
});

// https://github.com/denoland/deno/issues/32330
Deno.test(async function testSha3DigestAlgorithms() {
  function toHex(buf: ArrayBuffer): string {
    return [...new Uint8Array(buf)]
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("");
  }

  const data = new TextEncoder().encode("Hello, Deno!");

  // SHA3-256 produces 32 bytes
  // deno-lint-ignore camelcase
  const sha3_256 = await crypto.subtle.digest("SHA3-256", data);
  assertEquals(sha3_256.byteLength, 32);

  // SHA3-384 produces 48 bytes
  // deno-lint-ignore camelcase
  const sha3_384 = await crypto.subtle.digest("SHA3-384", data);
  assertEquals(sha3_384.byteLength, 48);

  // SHA3-512 produces 64 bytes
  // deno-lint-ignore camelcase
  const sha3_512 = await crypto.subtle.digest("SHA3-512", data);
  assertEquals(sha3_512.byteLength, 64);

  // Verify deterministic: same input always gives same output
  // deno-lint-ignore camelcase
  const sha3_256_again = await crypto.subtle.digest("SHA3-256", data);
  assertEquals(toHex(sha3_256), toHex(sha3_256_again));
});

Deno.test(async function testSha3DigestKnownVectors() {
  function toHex(buf: ArrayBuffer): string {
    return [...new Uint8Array(buf)]
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("");
  }

  // Empty input test vectors (from NIST)
  const empty = new Uint8Array(0);

  assertEquals(
    toHex(await crypto.subtle.digest("SHA3-256", empty)),
    "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
  );
  assertEquals(
    toHex(await crypto.subtle.digest("SHA3-384", empty)),
    "0c63a75b845e4f7d01107d852e4c2485c51a50aaaa94fc61995e71bbee983a2ac3713831264adb47fb6bd1e058d5f004",
  );
  assertEquals(
    toHex(await crypto.subtle.digest("SHA3-512", empty)),
    "a69f73cca23a9ac5c8b567dc185a756e97c982164fe25859e0d1dcc1475c80a615b2123af1f5f94c11e3e9402c3ac558f500199d95b6d3e301758586281dcd26",
  );
});

Deno.test(async function testSha3DigestVariousInputTypes() {
  const text = new TextEncoder().encode("test");
  const expected = await crypto.subtle.digest("SHA3-256", text);

  // ArrayBuffer input
  const fromBuffer = await crypto.subtle.digest("SHA3-256", text.buffer);
  assertEquals(
    new Uint8Array(fromBuffer),
    new Uint8Array(expected),
  );

  // DataView input
  const fromDataView = await crypto.subtle.digest(
    "SHA3-256",
    new DataView(text.buffer),
  );
  assertEquals(
    new Uint8Array(fromDataView),
    new Uint8Array(expected),
  );
});

// Regression test for https://github.com/denoland/deno/issues/30243
// Importing a PKCS#8 RSA key with the wrong algorithm (ECDSA) should throw, not panic.
Deno.test("crypto.subtle.importKey PKCS#8 with wrong algorithm does not panic", async () => {
  const rsaKey = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );

  const pkcs8 = await crypto.subtle.exportKey("pkcs8", rsaKey.privateKey);

  await assertRejects(() =>
    crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "ECDSA", namedCurve: "P-256" },
      true,
      ["sign"],
    )
  );
});

// Regression test for https://github.com/denoland/deno/issues/33032
// Importing a raw X25519 public key whose length is not 32 bytes
// must throw a DataError DOMException, not panic.
Deno.test(async function x25519ImportRawInvalidLength() {
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "raw",
        new Uint8Array(0),
        "X25519",
        false,
        [],
      ),
    DOMException,
    "Invalid key data",
  );

  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "raw",
        new Uint8Array(33),
        "X25519",
        false,
        [],
      ),
    DOMException,
    "Invalid key data",
  );
});

// Importing a raw X448 public key whose length is not 56 bytes
// must throw a DataError DOMException, not panic.
Deno.test(async function x448ImportRawInvalidLength() {
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "raw",
        new Uint8Array(0),
        "X448",
        false,
        [],
      ),
    DOMException,
    "Invalid key data",
  );
});

// Importing a raw Ed25519 public key whose length is not 32 bytes
// must throw a DataError DOMException, not panic.
Deno.test(async function ed25519ImportRawInvalidLength() {
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "raw",
        new Uint8Array(0),
        "Ed25519",
        false,
        ["verify"],
      ),
    DOMException,
    "Invalid key data",
  );
});

// Regression test: end-user code cannot construct `Crypto`, `SubtleCrypto`,
// or `CryptoKey` directly. Each must throw a `TypeError` with
// `code: 'ERR_ILLEGAL_CONSTRUCTOR'`, matching Node and the upstream
// `parallel/test-webcrypto-constructors.js` shape.
Deno.test("crypto constructors throw ERR_ILLEGAL_CONSTRUCTOR", () => {
  for (
    const [Ctor, label] of [
      [CryptoKey, "CryptoKey"],
      [SubtleCrypto, "SubtleCrypto"],
      [Crypto, "Crypto"],
    ] as const
  ) {
    const err = assertThrows(
      () => new Ctor(),
      TypeError,
      "Illegal constructor",
      `${label}: expected TypeError`,
    );
    assertEquals(
      // deno-lint-ignore no-explicit-any
      (err as any).code,
      "ERR_ILLEGAL_CONSTRUCTOR",
      `${label}: code`,
    );
  }
});

// Tests for WICG "Modern Algorithms in the Web Cryptography API"
// https://wicg.github.io/webcrypto-modern-algos/

Deno.test(async function chaCha20Poly1305RoundTrip() {
  const key = await crypto.subtle.generateKey(
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  ) as CryptoKey;
  assertEquals(key.algorithm.name, "ChaCha20-Poly1305");
  assertEquals(key.type, "secret");

  // Per https://wicg.github.io/webcrypto-modern-algos AEAD parameters use `iv`.
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const plaintext = new TextEncoder().encode("Hello, ChaCha20-Poly1305!");
  const aad = new TextEncoder().encode("authentic-aad");

  const ciphertext = await crypto.subtle.encrypt(
    { name: "ChaCha20-Poly1305", iv, additionalData: aad },
    key,
    plaintext,
  );
  // Ciphertext includes the 16-byte Poly1305 tag.
  assertEquals(ciphertext.byteLength, plaintext.byteLength + 16);

  const decrypted = await crypto.subtle.decrypt(
    { name: "ChaCha20-Poly1305", iv, additionalData: aad },
    key,
    ciphertext,
  );
  assertEquals(new Uint8Array(decrypted), plaintext);
});

Deno.test(async function chaCha20Poly1305TamperDetected() {
  const key = await crypto.subtle.generateKey(
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  ) as CryptoKey;
  const iv = new Uint8Array(12);
  const plaintext = new Uint8Array([1, 2, 3, 4]);
  const ciphertext = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "ChaCha20-Poly1305", iv },
      key,
      plaintext,
    ),
  );
  // Flip a bit in the ciphertext to corrupt the tag.
  ciphertext[ciphertext.length - 1] ^= 1;
  await assertRejects(() =>
    crypto.subtle.decrypt(
      { name: "ChaCha20-Poly1305", iv },
      key,
      ciphertext,
    ), DOMException);
});

Deno.test(async function chaCha20Poly1305RejectsBadIvLength() {
  const key = await crypto.subtle.generateKey(
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  ) as CryptoKey;
  const badIv = new Uint8Array(11); // not 12
  await assertRejects(() =>
    crypto.subtle.encrypt(
      { name: "ChaCha20-Poly1305", iv: badIv },
      key,
      new Uint8Array(1),
    ), DOMException);
});

Deno.test(async function chaCha20Poly1305ImportRawSecretKey() {
  const subtle = crypto.subtle;
  const raw = new Uint8Array(32).fill(0x42);
  const key = await subtle.importKey(
    "raw-secret",
    raw,
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  );
  const exported = new Uint8Array(await subtle.exportKey("raw-secret", key));
  assertEquals(exported, raw);
});

Deno.test(async function chaCha20Poly1305ImportExportJwk() {
  const subtle = crypto.subtle;
  const raw = new Uint8Array(32).fill(0x42);
  const imported = await subtle.importKey(
    "raw-secret",
    raw,
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  );
  const jwk = await subtle.exportKey("jwk", imported);
  assertEquals(jwk.kty, "oct");
  assertEquals(jwk.alg, "C20P");

  const key = await subtle.importKey(
    "jwk",
    jwk,
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  );
  const exported = new Uint8Array(await subtle.exportKey("raw-secret", key));
  assertEquals(exported, raw);
});

// deriveKey() must work for modern symmetric algorithms: its internal import
// step uses "raw-secret", which ChaCha20-Poly1305 accepts.
Deno.test(async function chaCha20Poly1305DeriveKey() {
  const subtle = crypto.subtle;
  const baseKey = await subtle.importKey(
    "raw",
    new Uint8Array(16),
    { name: "HKDF" },
    false,
    ["deriveKey"],
  );
  const derived = await subtle.deriveKey(
    {
      name: "HKDF",
      hash: "SHA-256",
      salt: new Uint8Array(0),
      info: new Uint8Array(0),
    },
    baseKey,
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  );
  assertEquals(derived.algorithm.name, "ChaCha20-Poly1305");
  assertEquals(derived.type, "secret");

  const iv = new Uint8Array(12);
  const ct = await subtle.encrypt(
    { name: "ChaCha20-Poly1305", iv },
    derived,
    new Uint8Array([1, 2, 3]),
  );
  const pt = await subtle.decrypt(
    { name: "ChaCha20-Poly1305", iv },
    derived,
    ct,
  );
  assertEquals(new Uint8Array(pt), new Uint8Array([1, 2, 3]));
});

// New symmetric algorithms only recognize "raw-secret", not the legacy "raw".
Deno.test(async function chaCha20Poly1305RejectsRawFormat() {
  const subtle = crypto.subtle;
  const raw = new Uint8Array(32).fill(0x42);
  await assertRejects(() =>
    subtle.importKey(
      "raw",
      raw,
      { name: "ChaCha20-Poly1305" },
      true,
      ["encrypt", "decrypt"],
    ), DOMException);

  const key = await subtle.importKey(
    "raw-secret",
    raw,
    { name: "ChaCha20-Poly1305" },
    true,
    ["encrypt", "decrypt"],
  );
  await assertRejects(() => subtle.exportKey("raw", key), DOMException);
});

// For existing symmetric algorithms "raw" is an alias of "raw-secret".
Deno.test(async function rawSecretAliasForExistingSymmetricAlgorithms() {
  const subtle = crypto.subtle;
  const raw = new Uint8Array(16).fill(0x11);

  // AES-GCM round-trips through both "raw" and "raw-secret".
  const aesKey = await subtle.importKey(
    "raw-secret",
    raw,
    { name: "AES-GCM" },
    true,
    ["encrypt", "decrypt"],
  );
  assertEquals(new Uint8Array(await subtle.exportKey("raw", aesKey)), raw);
  assertEquals(
    new Uint8Array(await subtle.exportKey("raw-secret", aesKey)),
    raw,
  );

  // HMAC round-trips through both "raw" and "raw-secret".
  const hmacKey = await subtle.importKey(
    "raw-secret",
    raw,
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign", "verify"],
  );
  assertEquals(
    new Uint8Array(await subtle.exportKey("raw-secret", hmacKey)),
    raw,
  );

  // HKDF accepts "raw-secret" as well.
  await subtle.importKey(
    "raw-secret",
    raw,
    { name: "HKDF" },
    false,
    ["deriveBits"],
  );
});

// For existing asymmetric algorithms "raw-public" is an alias of "raw".
// https://wicg.github.io/webcrypto-modern-algos/#subtlecrypto-interface-keyformat
Deno.test(async function rawPublicAliasForExistingAsymmetricAlgorithms() {
  const subtle = crypto.subtle;

  // deno-lint-ignore no-explicit-any
  const cases: [any, KeyUsage[], KeyUsage[]][] = [
    [{ name: "ECDSA", namedCurve: "P-256" }, ["sign", "verify"], ["verify"]],
    [{ name: "ECDH", namedCurve: "P-256" }, ["deriveBits"], []],
    [{ name: "Ed25519" }, ["sign", "verify"], ["verify"]],
    [{ name: "Ed448" }, ["sign", "verify"], ["verify"]],
    [{ name: "X25519" }, ["deriveBits"], []],
    [{ name: "X448" }, ["deriveBits"], []],
  ];

  for (const [algorithm, keyUsages, publicKeyUsages] of cases) {
    const { publicKey, privateKey } = await subtle.generateKey(
      algorithm,
      true,
      keyUsages,
    );

    // "raw-public" export yields the same bytes as "raw".
    const raw = new Uint8Array(await subtle.exportKey("raw", publicKey));
    const rawPublic = new Uint8Array(
      await subtle.exportKey("raw-public", publicKey),
    );
    assertEquals(rawPublic, raw);

    // "raw-public" import round-trips back to the same key bytes.
    const imported = await subtle.importKey(
      "raw-public",
      raw,
      algorithm,
      true,
      publicKeyUsages,
    );
    assertEquals(imported.type, "public");
    assertEquals(
      new Uint8Array(await subtle.exportKey("raw-public", imported)),
      raw,
    );

    // "raw-public" is only valid for public keys.
    await assertRejects(
      () => subtle.exportKey("raw-public", privateKey),
      DOMException,
    );
  }
});

// X448 private keys must be exportable to JWK (kty=OKP, crv=X448, x + d),
// mirroring X25519. Regression test for the previously-missing private export.
Deno.test(async function x448JwkExportImportRoundtrip() {
  const { publicKey, privateKey } = await crypto.subtle.generateKey(
    { name: "X448" },
    true,
    ["deriveBits"],
  );

  // Public JWK export: only x.
  const pubJwk = await crypto.subtle.exportKey("jwk", publicKey);
  assertEquals(pubJwk.kty, "OKP");
  assertEquals(pubJwk.crv, "X448");
  assert(typeof pubJwk.x === "string" && pubJwk.x.length > 0);
  assertEquals(pubJwk.d, undefined);

  // Private JWK export: both x (derived public) and d (private scalar).
  const privJwk = await crypto.subtle.exportKey("jwk", privateKey);
  assertEquals(privJwk.kty, "OKP");
  assertEquals(privJwk.crv, "X448");
  assert(typeof privJwk.x === "string" && privJwk.x.length > 0);
  assert(typeof privJwk.d === "string" && privJwk.d.length > 0);
  // The exported public component matches the standalone public key export.
  assertEquals(privJwk.x, pubJwk.x);

  // Re-import the private JWK and confirm a stable round-trip.
  const reimported = await crypto.subtle.importKey(
    "jwk",
    privJwk,
    { name: "X448" },
    true,
    ["deriveBits"],
  );
  assertEquals(reimported.type, "private");
  const privJwk2 = await crypto.subtle.exportKey("jwk", reimported);
  assertEquals(privJwk2.d, privJwk.d);
  assertEquals(privJwk2.x, privJwk.x);

  // Derived bits are identical whether using the original or re-imported key.
  const bits1 = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X448", public: publicKey },
      privateKey,
      224,
    ),
  );
  const bits2 = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X448", public: publicKey },
      reimported,
      224,
    ),
  );
  assertEquals(bits1, bits2);
});

// X448 must derive the correct public key from a known private scalar
// (RFC 7748 requires clamping the scalar, not reducing it mod the group
// order). Regression test for denoland/deno#35155.
Deno.test(async function x448DerivesCorrectPublicKey() {
  const scalar = decodeHex(
    "27a4354608f3bdd38f1f5af305f3e0682efe4e25808249d8fcb55927f6a9f446b8dc1d0a2c3b8cb133a5673b59a6d55ce754ec0c9a555401",
  );
  const expected =
    "145d083ea7a6379dbb32dcbd8aff4c206ea5d069b75e96c6dd2a3e38f441471ac97adca641fdad66685a96f32b7c3e064635fab3cc89234e";

  async function rawPublicKey(privateKey: CryptoKey): Promise<string> {
    const publicKey = await crypto.subtle.getPublicKey(privateKey, []);
    return encodeHex(
      new Uint8Array(await crypto.subtle.exportKey("raw", publicKey)),
    );
  }

  // Imported as PKCS#8.
  const pkcs8Prefix = decodeHex("3046020100300506032b656f043a0438");
  const pkcs8Bytes = new Uint8Array(pkcs8Prefix.length + scalar.length);
  pkcs8Bytes.set(pkcs8Prefix);
  pkcs8Bytes.set(scalar, pkcs8Prefix.length);
  const pkcs8Key = await crypto.subtle.importKey(
    "pkcs8",
    pkcs8Bytes,
    "X448",
    true,
    ["deriveBits"],
  );
  assertEquals(await rawPublicKey(pkcs8Key), expected);

  // Imported as private JWK.
  const jwkKey = await crypto.subtle.importKey(
    "jwk",
    {
      kty: "OKP",
      crv: "X448",
      d: btoaUrlSafe(scalar),
      x: btoaUrlSafe(decodeHex(expected)),
      key_ops: ["deriveBits"],
      ext: true,
    },
    "X448",
    true,
    ["deriveBits"],
  );
  assertEquals(await rawPublicKey(jwkKey), expected);
});

function decodeHex(s: string): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(s.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(s.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function encodeHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function btoaUrlSafe(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

Deno.test(async function hmacSha3SignVerify() {
  for (const hash of ["SHA3-256", "SHA3-384", "SHA3-512"]) {
    const key = await crypto.subtle.generateKey(
      { name: "HMAC", hash },
      true,
      ["sign", "verify"],
    ) as CryptoKey;
    const data = new TextEncoder().encode("modern algorithms");
    const sig = await crypto.subtle.sign("HMAC", key, data);
    const ok = await crypto.subtle.verify("HMAC", key, sig, data);
    assert(ok, `HMAC ${hash} verify`);
  }
});

Deno.test(async function cshakeDigest() {
  // cSHAKE with empty function name and empty customization equals SHAKE.
  // The spec defines no standalone SHAKE algorithm; SHAKE is reachable only
  // as cSHAKE with empty N and S. Reference vector is SHAKE128("hello", 128).
  const data = new TextEncoder().encode("hello");
  const shake = "8eb4b6a932f280335ee1a279f8c208a3";
  const cshake = new Uint8Array(
    await crypto.subtle.digest(
      {
        name: "cSHAKE128",
        outputLength: 128,
        functionName: new Uint8Array(0),
        customization: new Uint8Array(0),
      },
      data,
    ),
  );
  assertEquals(
    [...cshake].map((b) => b.toString(16).padStart(2, "0")).join(""),
    shake,
  );

  // Non-empty customization changes the output.
  const customized = new Uint8Array(
    await crypto.subtle.digest(
      {
        name: "cSHAKE128",
        outputLength: 128,
        customization: new TextEncoder().encode("Email Signature"),
      },
      data,
    ),
  );
  assert(customized.length === 16);
  // Must differ from plain SHAKE (cSHAKE with empty customization).
  const customizedHex = [...customized].map((b) =>
    b.toString(16).padStart(2, "0")
  ).join("");
  assert(customizedHex !== shake);
});

Deno.test(async function turboShakeDigest() {
  const data = new TextEncoder().encode("hello");
  const ts128 = new Uint8Array(
    await crypto.subtle.digest(
      { name: "TurboSHAKE128", outputLength: 256 },
      data,
    ),
  );
  assertEquals(ts128.length, 32);

  // Different domain separation byte produces different output.
  const ts128Alt = new Uint8Array(
    await crypto.subtle.digest(
      {
        name: "TurboSHAKE128",
        outputLength: 256,
        domainSeparation: 0x06,
      },
      data,
    ),
  );
  assert(ts128.length === ts128Alt.length);
  let differs = false;
  for (let i = 0; i < ts128.length; i++) {
    if (ts128[i] !== ts128Alt[i]) {
      differs = true;
      break;
    }
  }
  assert(differs);
});

Deno.test(async function kangarooTwelveDigest() {
  const data = new TextEncoder().encode("hello");
  const kt = new Uint8Array(
    await crypto.subtle.digest(
      { name: "KT128", outputLength: 256 },
      data,
    ),
  );
  assertEquals(kt.length, 32);

  const alias = new Uint8Array(
    await crypto.subtle.digest(
      { name: "KangarooTwelve", outputLength: 256 },
      data,
    ),
  );
  assertEquals(alias, kt);

  const customized = new Uint8Array(
    await crypto.subtle.digest(
      {
        name: "KT128",
        outputLength: 256,
        customization: new TextEncoder().encode("Deno"),
      },
      data,
    ),
  );
  assertEquals(customized.length, kt.length);
  assertNotEquals(customized, kt);

  const kt256 = new Uint8Array(
    await crypto.subtle.digest(
      { name: "KT256", outputLength: 512 },
      new Uint8Array(),
    ),
  );
  assertEquals(
    kt256,
    new Uint8Array([
      0xb2,
      0x3d,
      0x2e,
      0x9c,
      0xea,
      0x9f,
      0x49,
      0x04,
      0xe0,
      0x2b,
      0xec,
      0x06,
      0x81,
      0x7f,
      0xc1,
      0x0c,
      0xe3,
      0x8c,
      0xe8,
      0xe9,
      0x3e,
      0xf4,
      0xc8,
      0x9e,
      0x65,
      0x37,
      0x07,
      0x6a,
      0xf8,
      0x64,
      0x64,
      0x04,
      0xe3,
      0xe8,
      0xb6,
      0x81,
      0x07,
      0xb8,
      0x83,
      0x3a,
      0x5d,
      0x30,
      0x49,
      0x0a,
      0xa3,
      0x34,
      0x82,
      0x35,
      0x3f,
      0xd4,
      0xad,
      0xc7,
      0x14,
      0x8e,
      0xcb,
      0x78,
      0x28,
      0x55,
      0x00,
      0x3a,
      0xae,
      0xbd,
      0xe4,
      0xa9,
    ]),
  );
});

Deno.test(async function kmacSignVerifyAndJwkRoundTrip() {
  const data = new TextEncoder().encode("modern algorithms");
  const params: KmacParams = {
    name: "KMAC128",
    outputLength: 256,
    customization: new TextEncoder().encode("Deno"),
  };
  const key = await crypto.subtle.generateKey(
    { name: "KMAC128", length: 128 },
    true,
    ["sign", "verify"],
  ) as CryptoKey;
  assertEquals(key.algorithm as KmacKeyAlgorithm, {
    name: "KMAC128",
    length: 128,
  });

  const sig = await crypto.subtle.sign(params, key, data);
  assertEquals(sig.byteLength, 32);
  assert(await crypto.subtle.verify(params, key, sig, data));
  assertEquals(
    await crypto.subtle.verify(
      params,
      key,
      sig,
      new TextEncoder().encode("changed"),
    ),
    false,
  );

  const jwk = await crypto.subtle.exportKey("jwk", key);
  assertEquals(jwk.kty, "oct");
  assertEquals(jwk.alg, "K128");
  assertEquals(jwk.key_ops, ["sign", "verify"]);
  const imported = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "KMAC128", length: 128 },
    true,
    ["sign", "verify"],
  );
  assert(await crypto.subtle.verify(params, imported, sig, data));
});

// All twelve SLH-DSA parameter sets are registered and import their public
// keys. Signing with the "s" sets takes minutes in a debug build, so only
// SLH-DSA-SHA2-128f signs here; the SHAKE sets sign in the tests below.
Deno.test(async function slhDsaAllParameterSets() {
  for (const hash of ["SHA2", "SHAKE"]) {
    for (const [level, publicKeyLength] of [[128, 32], [192, 48], [256, 64]]) {
      for (const tradeoff of ["s", "f"]) {
        const name = `SLH-DSA-${hash}-${level}${tradeoff}`;
        for (
          const op of ["generateKey", "sign", "verify", "getPublicKey"] as const
        ) {
          assert(SubtleCrypto.supports(op, name), `${op} ${name}`);
        }
        const key = await crypto.subtle.importKey(
          "raw-public",
          new Uint8Array(publicKeyLength),
          name,
          true,
          ["verify"],
        );
        assertEquals(key.algorithm.name, name);
      }
    }
  }
  const name = "SLH-DSA-SHA2-128f";
  const pair = await crypto.subtle.generateKey(
    name,
    false,
    ["sign", "verify"],
  );
  const data = new Uint8Array([1, 2, 3]);
  const signature = await crypto.subtle.sign(name, pair.privateKey, data);
  assertEquals(signature.byteLength, 17088);
  assert(await crypto.subtle.verify(name, pair.publicKey, signature, data));
});

Deno.test(async function slhDsaContextLongerThan255BytesIsOperationError() {
  const algorithm = "SLH-DSA-SHAKE-128f";
  const pair = await crypto.subtle.generateKey(
    algorithm,
    false,
    ["sign", "verify"],
  );
  const data = new TextEncoder().encode("payload");
  const params: ContextParams = {
    name: algorithm,
    context: new Uint8Array(256),
  };
  const err = await assertRejects(
    () => crypto.subtle.sign(params, pair.privateKey, data),
    DOMException,
  );
  assertEquals(err.name, "OperationError");
  // Verify (draft 9.4.2) has no context step: it returns what FIPS 205
  // slh_verify returns, which is false for a context over 255 bytes.
  const signature = await crypto.subtle.sign(algorithm, pair.privateKey, data);
  assertEquals(
    await crypto.subtle.verify(params, pair.publicKey, signature, data),
    false,
  );
});

Deno.test(async function slhDsaSignVerifyAndExportRoundTrips() {
  const algorithm = "SLH-DSA-SHAKE-128f";
  const pair = await crypto.subtle.generateKey(
    algorithm,
    true,
    ["sign", "verify"],
  );
  const subtle = crypto.subtle;
  const data = new TextEncoder().encode("stateless hash signatures");
  const params: ContextParams = {
    name: algorithm,
    context: new TextEncoder().encode("deno"),
  };
  const signature = await crypto.subtle.sign(params, pair.privateKey, data);
  assert(await crypto.subtle.verify(params, pair.publicKey, signature, data));
  assertEquals(
    await crypto.subtle.verify(
      params,
      pair.publicKey,
      signature,
      new TextEncoder().encode("changed"),
    ),
    false,
  );

  const rawPublic = await subtle.exportKey(
    "raw-public",
    pair.publicKey,
  ) as ArrayBuffer;
  const rawPrivate = await subtle.exportKey(
    "raw-private",
    pair.privateKey,
  ) as ArrayBuffer;
  assertEquals(rawPublic.byteLength, 32);
  assertEquals(rawPrivate.byteLength, 64);
  const importedPublic = await subtle.importKey(
    "raw-public",
    rawPublic,
    algorithm,
    true,
    ["verify"],
  );
  const importedPrivate = await subtle.importKey(
    "raw-private",
    rawPrivate,
    algorithm,
    true,
    ["sign"],
  );
  assert(await crypto.subtle.verify(params, importedPublic, signature, data));
  assertEquals(importedPrivate.type, "private");

  const spki = await crypto.subtle.exportKey("spki", pair.publicKey);
  const pkcs8 = await crypto.subtle.exportKey("pkcs8", pair.privateKey);
  const spkiPublic = await crypto.subtle.importKey(
    "spki",
    spki,
    algorithm,
    true,
    ["verify"],
  );
  const pkcs8Private = await crypto.subtle.importKey(
    "pkcs8",
    pkcs8,
    algorithm,
    true,
    ["sign"],
  );
  assert(await crypto.subtle.verify(params, spkiPublic, signature, data));
  assertEquals(pkcs8Private.type, "private");

  const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
  assertEquals(jwk.kty, "AKP");
  assertEquals(jwk.alg, algorithm);
  assert(jwk.pub);
  assert(jwk.priv);
  const jwkPrivate = await crypto.subtle.importKey(
    "jwk",
    jwk,
    algorithm,
    true,
    ["sign"],
  );
  assertEquals(jwkPrivate.type, "private");

  const derivedPublic = await subtle.getPublicKey(
    pair.privateKey,
    ["verify"],
  );
  assert(await crypto.subtle.verify(params, derivedPublic, signature, data));
});

// https://github.com/denoland/deno/pull/35708
// Exercise every "raw-*" KeyFormat variant through the *typed* `crypto.subtle`
// API (no `as any`/`AnyAlg` cast on the `format` argument). This round-trips the
// runtime and also guards that lib.deno_crypto.d.ts's `KeyFormat` union stays in
// sync with the formats importKey()/exportKey() actually accept: if any variant
// were dropped from the type, this test would fail to type-check.
Deno.test(async function webcryptoRawKeyFormatVariants() {
  // raw-secret: symmetric AES-GCM key.
  const aesKey = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );
  const rawSecret = await crypto.subtle.exportKey("raw-secret", aesKey);
  assertEquals(rawSecret.byteLength, 32);
  const importedSecret = await crypto.subtle.importKey(
    "raw-secret",
    rawSecret,
    "AES-GCM",
    true,
    ["encrypt", "decrypt"],
  );
  assertEquals(importedSecret.type, "secret");
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("raw-secret", importedSecret)),
    new Uint8Array(rawSecret),
  );

  // raw-public / raw-private: SLH-DSA key pair.
  const slhDsa = "SLH-DSA-SHAKE-128f";
  const slhPair = await crypto.subtle.generateKey(
    slhDsa,
    true,
    ["sign", "verify"],
  );
  const rawPublic = await crypto.subtle.exportKey(
    "raw-public",
    slhPair.publicKey,
  );
  const rawPrivate = await crypto.subtle.exportKey(
    "raw-private",
    slhPair.privateKey,
  );
  assertEquals(rawPublic.byteLength, 32);
  assertEquals(rawPrivate.byteLength, 64);
  const importedPublic = await crypto.subtle.importKey(
    "raw-public",
    rawPublic,
    slhDsa,
    true,
    ["verify"],
  );
  const importedPrivate = await crypto.subtle.importKey(
    "raw-private",
    rawPrivate,
    slhDsa,
    true,
    ["sign"],
  );
  assertEquals(importedPublic.type, "public");
  assertEquals(importedPrivate.type, "private");

  // raw-seed: ML-DSA private key seed.
  const mlDsa = "ML-DSA-65";
  const mlPair = await crypto.subtle.generateKey(
    mlDsa,
    true,
    ["sign", "verify"],
  );
  const rawSeed = await crypto.subtle.exportKey("raw-seed", mlPair.privateKey);
  assertEquals(rawSeed.byteLength, 32);
  const importedSeed = await crypto.subtle.importKey(
    "raw-seed",
    rawSeed,
    mlDsa,
    true,
    ["sign"],
  );
  assertEquals(importedSeed.type, "private");
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("raw-seed", importedSeed)),
    new Uint8Array(rawSeed),
  );
});

Deno.test(async function argon2DeriveBitsRfcVectors() {
  const password = new Uint8Array(32).fill(0x01);
  const nonce = new Uint8Array(16).fill(0x02);
  const secretValue = new Uint8Array(8).fill(0x03);
  const associatedData = new Uint8Array(12).fill(0x04);
  const vectors = [
    {
      name: "Argon2d",
      expected: [
        0x51,
        0x2b,
        0x39,
        0x1b,
        0x6f,
        0x11,
        0x62,
        0x97,
        0x53,
        0x71,
        0xd3,
        0x09,
        0x19,
        0x73,
        0x42,
        0x94,
        0xf8,
        0x68,
        0xe3,
        0xbe,
        0x39,
        0x84,
        0xf3,
        0xc1,
        0xa1,
        0x3a,
        0x4d,
        0xb9,
        0xfa,
        0xbe,
        0x4a,
        0xcb,
      ],
    },
    {
      name: "Argon2i",
      expected: [
        0xc8,
        0x14,
        0xd9,
        0xd1,
        0xdc,
        0x7f,
        0x37,
        0xaa,
        0x13,
        0xf0,
        0xd7,
        0x7f,
        0x24,
        0x94,
        0xbd,
        0xa1,
        0xc8,
        0xde,
        0x6b,
        0x01,
        0x6d,
        0xd3,
        0x88,
        0xd2,
        0x99,
        0x52,
        0xa4,
        0xc4,
        0x67,
        0x2b,
        0x6c,
        0xe8,
      ],
    },
    {
      name: "Argon2id",
      expected: [
        0x0d,
        0x64,
        0x0d,
        0xf5,
        0x8d,
        0x78,
        0x76,
        0x6c,
        0x08,
        0xc0,
        0x37,
        0xa3,
        0x4a,
        0x8b,
        0x53,
        0xc9,
        0xd0,
        0x1e,
        0xf0,
        0x45,
        0x2d,
        0x75,
        0xb6,
        0x5e,
        0xb5,
        0x25,
        0x20,
        0xe9,
        0x6b,
        0x01,
        0xe6,
        0x59,
      ],
    },
  ];

  for (const vector of vectors) {
    const key = await crypto.subtle.importKey(
      "raw-secret",
      password,
      vector.name,
      false,
      ["deriveBits"],
    );
    const derived = new Uint8Array(
      await crypto.subtle.deriveBits(
        {
          name: vector.name,
          memory: 32,
          passes: 3,
          parallelism: 4,
          nonce,
          secretValue,
          associatedData,
        },
        key,
        256,
      ),
    );
    assertEquals(derived, new Uint8Array(vector.expected));
  }
});

Deno.test(async function shakeFamilyRequiresOutputLength() {
  // The modern WebCrypto algorithms spec renamed the output length dictionary
  // member from `length` to `outputLength`. Passing the legacy `length` member
  // (with no `outputLength`) must be treated as a missing required member.
  // https://wicg.github.io/webcrypto-modern-algos/#cshake-params
  const data = new Uint8Array(0);
  const names = [
    "cSHAKE128",
    "cSHAKE256",
    "TurboSHAKE128",
    "TurboSHAKE256",
    "KT128",
  ];
  for (const name of names) {
    await assertRejects(
      () => crypto.subtle.digest({ name, length: 256 } as Algorithm, data),
      TypeError,
      "outputLength",
    );
  }

  // `outputLength` succeeds.
  const out = new Uint8Array(
    await crypto.subtle.digest(
      { name: "cSHAKE128", outputLength: 256 },
      data,
    ),
  );
  assertEquals(out.length, 32);
});

// Ende hashes whole bytes, so every XOF rejects an `outputLength` that isn't a
// multiple of 8. TurboSHAKE and KangarooTwelve also reject 0, and TurboSHAKE's
// `domainSeparation` must be 0x01 to 0x7F.
Deno.test(async function xofParameterLimits() {
  const data = new Uint8Array(4);
  for (const name of ["cSHAKE128", "TurboSHAKE256", "KT128"]) {
    await assertRejectsDom(
      () => crypto.subtle.digest({ name, outputLength: 12 }, data),
      "OperationError",
      name,
    );
  }
  for (const name of ["TurboSHAKE128", "KT256"]) {
    await assertRejectsDom(
      () => crypto.subtle.digest({ name, outputLength: 0 }, data),
      "OperationError",
      name,
    );
  }
  const empty = await crypto.subtle.digest(
    { name: "cSHAKE256", outputLength: 0 },
    data,
  );
  assertEquals(empty.byteLength, 0);
  for (const domainSeparation of [0x00, 0x80]) {
    await assertRejectsDom(
      () =>
        crypto.subtle.digest(
          { name: "TurboSHAKE128", outputLength: 256, domainSeparation },
          data,
        ),
      "OperationError",
      `domainSeparation ${domainSeparation}`,
    );
  }
  for (const domainSeparation of [0x01, 0x7f]) {
    const out = await crypto.subtle.digest(
      { name: "TurboSHAKE128", outputLength: 256, domainSeparation },
      data,
    );
    assertEquals(out.byteLength, 32);
  }
});

// ML-KEM (FIPS 203) — post-quantum key encapsulation.
// https://wicg.github.io/webcrypto-modern-algos/#ml-kem

const ML_KEM_VARIANTS = [
  { name: "ML-KEM-512", pubLen: 800, privLen: 1632, ctLen: 768 },
  { name: "ML-KEM-768", pubLen: 1184, privLen: 2400, ctLen: 1088 },
  { name: "ML-KEM-1024", pubLen: 1568, privLen: 3168, ctLen: 1568 },
] as const;

for (const variant of ML_KEM_VARIANTS) {
  Deno.test(`mlKemGenerateAndRoundTrip:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      [
        "encapsulateKey",
        "encapsulateBits",
        "decapsulateKey",
        "decapsulateBits",
      ],
    );
    assertEquals(kp.publicKey.algorithm.name, variant.name);
    assertEquals(kp.privateKey.algorithm.name, variant.name);
    assertEquals(kp.publicKey.type, "public");
    assertEquals(kp.privateKey.type, "private");

    // encapsulateBits / decapsulateBits round trip.
    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      kp.publicKey,
    );
    assertEquals(enc.ciphertext.byteLength, variant.ctLen);
    assertEquals(enc.sharedKey.byteLength, 32);

    const decBits = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      kp.privateKey,
      enc.ciphertext,
    );
    assertEquals(decBits.byteLength, 32);
    assertEquals(new Uint8Array(decBits), new Uint8Array(enc.sharedKey));
  });

  Deno.test(`mlKemEncapsulateKeyDecapsulateKey:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      [
        "encapsulateKey",
        "decapsulateKey",
      ],
    );

    const { ciphertext, sharedKey: senderKey } = await crypto.subtle
      .encapsulateKey(
        { name: variant.name },
        kp.publicKey,
        { name: "HMAC", hash: "SHA-256" },
        true,
        ["sign", "verify"],
      );

    const receiverKey = await crypto.subtle.decapsulateKey(
      { name: variant.name },
      kp.privateKey,
      ciphertext,
      { name: "HMAC", hash: "SHA-256" },
      true,
      ["sign", "verify"],
    );

    // Sender signs, receiver verifies — proves both ends derived the same key.
    const data = new TextEncoder().encode("post-quantum hello");
    const sig = await crypto.subtle.sign("HMAC", senderKey, data);
    const ok = await crypto.subtle.verify("HMAC", receiverKey, sig, data);
    assert(ok, `HMAC verify with decapsulated key for ${variant.name}`);
  });

  Deno.test(`mlKemImportExportRawPublic:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    const exported = new Uint8Array(
      await crypto.subtle.exportKey("raw-public", kp.publicKey),
    );
    assertEquals(exported.length, variant.pubLen);

    const reimported = await crypto.subtle.importKey(
      "raw-public",
      exported,
      { name: variant.name },
      true,
      ["encapsulateBits"],
    );
    assertEquals(reimported.algorithm.name, variant.name);
    assertEquals(reimported.type, "public");

    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      reimported,
    );
    const dec = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      kp.privateKey,
      enc.ciphertext,
    );
    assertEquals(new Uint8Array(dec), new Uint8Array(enc.sharedKey));
  });

  Deno.test(`mlKemImportExportPkcs8Spki:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    const spki = new Uint8Array(
      await crypto.subtle.exportKey("spki", kp.publicKey),
    );
    const pkcs8 = new Uint8Array(
      await crypto.subtle.exportKey("pkcs8", kp.privateKey),
    );
    // PKCS#8 must use the seed-only form (a ~86-byte DER wrapping the 64-byte
    // seed), not the much larger expanded-key form (privLen + DER overhead)
    // that older Deno releases emitted.
    assert(
      pkcs8.length < 120,
      `${variant.name} pkcs8 should be seed-form, got ${pkcs8.length} bytes`,
    );

    const reimportedPub = await crypto.subtle.importKey(
      "spki",
      spki,
      { name: variant.name },
      true,
      ["encapsulateBits"],
    );
    const reimportedPriv = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: variant.name },
      true,
      ["decapsulateBits"],
    );

    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      reimportedPub,
    );
    const dec = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      reimportedPriv,
      enc.ciphertext,
    );
    assertEquals(new Uint8Array(dec), new Uint8Array(enc.sharedKey));
  });

  Deno.test(`mlKemImportExportRawSeed:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    const seed = new Uint8Array(
      await crypto.subtle.exportKey("raw-seed", kp.privateKey),
    );
    assertEquals(seed.length, 64);

    // Re-importing the seed must reproduce the same key (the embedded public
    // key derived from it lets us encapsulate to the original key pair).
    const reimported = await crypto.subtle.importKey(
      "raw-seed",
      seed,
      { name: variant.name },
      true,
      ["decapsulateBits"],
    );
    assertEquals(reimported.algorithm.name, variant.name);
    assertEquals(reimported.type, "private");

    // The reimported key decapsulates ciphertext made for the original public.
    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      kp.publicKey,
    );
    const dec = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      reimported,
      enc.ciphertext,
    );
    assertEquals(new Uint8Array(dec), new Uint8Array(enc.sharedKey));

    // The seed re-exports identically.
    const seed2 = new Uint8Array(
      await crypto.subtle.exportKey("raw-seed", reimported),
    );
    assertEquals(seed2, seed);
  });

  Deno.test(`mlKemImportExportJwk:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    const privJwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
    assertEquals(privJwk.kty, "AKP");
    assertEquals(privJwk.alg, variant.name);
    assert(typeof privJwk.pub === "string");
    assert(typeof privJwk.priv === "string");
    assertEquals(privJwk.key_ops, ["decapsulateBits"]);
    assertEquals(privJwk.ext, true);

    const pubJwk = await crypto.subtle.exportKey("jwk", kp.publicKey);
    assertEquals(pubJwk.kty, "AKP");
    assertEquals(pubJwk.alg, variant.name);
    assert(typeof pubJwk.pub === "string");
    assertEquals(pubJwk.priv, undefined);
    assertEquals(pubJwk.key_ops, ["encapsulateBits"]);
    // The public key embedded in the private JWK matches the public JWK.
    assertEquals(privJwk.pub, pubJwk.pub);

    const reimportedPriv = await crypto.subtle.importKey(
      "jwk",
      privJwk,
      { name: variant.name },
      true,
      ["decapsulateBits"],
    );
    const reimportedPub = await crypto.subtle.importKey(
      "jwk",
      pubJwk,
      { name: variant.name },
      true,
      ["encapsulateBits"],
    );

    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      reimportedPub,
    );
    const dec = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      reimportedPriv,
      enc.ciphertext,
    );
    assertEquals(new Uint8Array(dec), new Uint8Array(enc.sharedKey));

    // The seed survives a JWK round-trip.
    const privJwk2 = await crypto.subtle.exportKey("jwk", reimportedPriv);
    assertEquals(privJwk2.priv, privJwk.priv);
    assertEquals(privJwk2.pub, privJwk.pub);
  });

  Deno.test(`mlKemRawPrivateNotSupported:${variant.name}`, async () => {
    // raw-private is not a spec format for ML-KEM (only raw-seed/pkcs8/jwk).
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );
    await assertRejects(
      () => crypto.subtle.exportKey("raw-private", kp.privateKey),
      DOMException,
    );
    await assertRejects(
      () =>
        crypto.subtle.importKey(
          "raw-private",
          new Uint8Array(variant.privLen),
          { name: variant.name },
          true,
          ["decapsulateBits"],
        ),
      DOMException,
    );
  });

  Deno.test(`mlKemGetPublicKey:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    // getPublicKey lives on SubtleCrypto.prototype, not CryptoKey.prototype.
    assertEquals(
      // deno-lint-ignore no-explicit-any
      typeof (kp.privateKey as any).getPublicKey,
      "undefined",
    );

    const derivedPub = await crypto.subtle.getPublicKey(
      kp.privateKey,
      ["encapsulateBits"],
    ) as CryptoKey;
    assertEquals(derivedPub.type, "public");
    assertEquals(derivedPub.algorithm.name, variant.name);
    assertEquals(derivedPub.usages, ["encapsulateBits"]);

    const originalPubBytes = new Uint8Array(
      await crypto.subtle.exportKey("raw-public", kp.publicKey),
    );
    const derivedPubBytes = new Uint8Array(
      await crypto.subtle.exportKey("raw-public", derivedPub),
    );
    assertEquals(derivedPubBytes, originalPubBytes);

    // Invalid public-key usages for the algorithm reject with SyntaxError.
    await assertRejects(
      () => crypto.subtle.getPublicKey(kp.privateKey, ["sign"]),
      DOMException,
    );

    // Public keys are not valid input.
    await assertRejects(
      () => crypto.subtle.getPublicKey(kp.publicKey, ["encapsulateBits"]),
      DOMException,
    );
  });

  Deno.test(`mlKemTamperedCiphertextRejected:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["encapsulateBits", "decapsulateBits"],
    );

    const enc = await crypto.subtle.encapsulateBits(
      { name: variant.name },
      kp.publicKey,
    );
    // Flip a bit somewhere in the middle of the ciphertext. ML-KEM uses
    // implicit rejection: corrupted ciphertexts decapsulate to a pseudo-random
    // value rather than throwing, so just check that the result differs.
    const corrupt = new Uint8Array(enc.ciphertext);
    corrupt[corrupt.length >> 1] ^= 0x01;
    const dec = await crypto.subtle.decapsulateBits(
      { name: variant.name },
      kp.privateKey,
      corrupt,
    );
    const expected = new Uint8Array(enc.sharedKey);
    const got = new Uint8Array(dec);
    let equal = got.length === expected.length;
    for (let i = 0; equal && i < got.length; i++) {
      if (got[i] !== expected[i]) equal = false;
    }
    assert(!equal, `Tampered ciphertext should yield different shared key`);
  });

  Deno.test(`mlKemBadCiphertextLengthRejected:${variant.name}`, async () => {
    const kp = await crypto.subtle.generateKey(
      { name: variant.name },
      true,
      ["decapsulateBits"],
    );
    await assertRejects(() =>
      crypto.subtle.decapsulateBits(
        { name: variant.name },
        kp.privateKey,
        new Uint8Array(variant.ctLen - 1),
      ), DOMException);
  });
}

Deno.test(async function mlKemAlgorithmMismatchRejected() {
  const kp = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  await assertRejects(() =>
    crypto.subtle.encapsulateBits({ name: "ML-KEM-768" }, kp.publicKey)
  );
});

Deno.test(async function mlKemRawSeedWrongLengthRejected() {
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "raw-seed",
        new Uint8Array(32),
        { name: "ML-KEM-512" },
        true,
        ["decapsulateBits"],
      ),
    DOMException,
  );
});

Deno.test(async function mlKemJwkWrongKtyRejected() {
  const kp = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  const jwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
  jwk.kty = "OKP";
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "jwk",
        jwk,
        { name: "ML-KEM-512" },
        true,
        ["decapsulateBits"],
      ),
    DOMException,
  );
});

Deno.test(async function mlKemJwkMismatchedPubRejected() {
  const kp = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  const privJwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
  // Replace the embedded public key with a different key's public key so it
  // no longer matches the seed.
  const other = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  const otherJwk = await crypto.subtle.exportKey("jwk", other.publicKey);
  privJwk.pub = otherJwk.pub;
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "jwk",
        privJwk,
        { name: "ML-KEM-512" },
        true,
        ["decapsulateBits"],
      ),
    DOMException,
  );
});

Deno.test(async function mlKemJwkMismatchedAlgRejected() {
  const kp = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  const jwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "jwk",
        jwk,
        { name: "ML-KEM-768" },
        true,
        ["decapsulateBits"],
      ),
    DOMException,
  );
});

Deno.test(async function mlKemJwkBadPrivateUsageRejected() {
  const kp = await crypto.subtle.generateKey(
    { name: "ML-KEM-512" },
    true,
    ["encapsulateBits", "decapsulateBits"],
  );
  const jwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "jwk",
        jwk,
        { name: "ML-KEM-512" },
        true,
        // A private (seed-bearing) JWK may only carry decapsulate usages.
        ["encapsulateBits"],
      ),
    DOMException,
  );
});

// The WICG spec requires PKCS#8 import to reject the (non-seed) expanded-key
// form with a NotSupportedError; only the seed form is supported.
Deno.test(async function mlKemPkcs8ExpandedFormRejected() {
  // The importer classifies a bare OCTET STRING privateKey as the expanded
  // form by its DER shape, before inspecting the contents, so arbitrary bytes
  // of the right size suffice. 1632 = ML-KEM-512 expanded private key size.
  const expanded = new Uint8Array(1632);

  // Build a minimal DER tag-length-value.
  const tlv = (tag: number, content: number[]): number[] => {
    let len: number[];
    if (content.length < 0x80) {
      len = [content.length];
    } else {
      const bytes: number[] = [];
      let n = content.length;
      while (n > 0) {
        bytes.unshift(n & 0xff);
        n >>= 8;
      }
      len = [0x80 | bytes.length, ...bytes];
    }
    return [tag, ...len, ...content];
  };
  // PrivateKeyInfo with privateKey ::= expandedKey OCTET STRING.
  const oid = [
    0x06,
    0x09,
    0x60,
    0x86,
    0x48,
    0x01,
    0x65,
    0x03,
    0x04,
    0x04,
    0x01,
  ];
  const version = [0x02, 0x01, 0x00];
  const alg = tlv(0x30, oid);
  const expandedKey = tlv(0x04, Array.from(expanded)); // OCTET STRING expandedKey
  const privateKey = tlv(0x04, expandedKey); // privateKey OCTET STRING
  const pkcs8 = new Uint8Array(
    tlv(0x30, [...version, ...alg, ...privateKey]),
  );

  const err = await assertRejects(
    () =>
      crypto.subtle.importKey(
        "pkcs8",
        pkcs8,
        { name: "ML-KEM-512" },
        true,
        ["decapsulateBits"],
      ),
    DOMException,
  );
  assertEquals((err as DOMException).name, "NotSupportedError");
});

// `getPublicKey` lives on SubtleCrypto.prototype and derives a public key from
// a private key for the classical asymmetric algorithms too.
Deno.test(async function subtleGetPublicKeyClassical() {
  const cases: {
    genAlg: Algorithm | EcKeyGenParams | RsaHashedKeyGenParams;
    usages: KeyUsage[];
    publicUsages: KeyUsage[];
    badUsage: KeyUsage;
  }[] = [
    {
      genAlg: { name: "ECDSA", namedCurve: "P-256" },
      usages: ["sign", "verify"],
      publicUsages: ["verify"],
      badUsage: "encrypt",
    },
    {
      genAlg: { name: "Ed25519" },
      usages: ["sign", "verify"],
      publicUsages: ["verify"],
      badUsage: "encrypt",
    },
    {
      genAlg: { name: "X25519" },
      usages: ["deriveBits", "deriveKey"],
      publicUsages: [],
      badUsage: "deriveBits",
    },
    {
      genAlg: {
        name: "RSA-PSS",
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash: "SHA-256",
      },
      usages: ["sign", "verify"],
      publicUsages: ["verify"],
      badUsage: "encrypt",
    },
  ];

  for (const c of cases) {
    const kp = await crypto.subtle.generateKey(
      c.genAlg,
      true,
      c.usages,
    ) as CryptoKeyPair;

    const derived = await crypto.subtle.getPublicKey(
      kp.privateKey,
      c.publicUsages,
    );
    assertEquals(derived.type, "public");
    assertEquals(derived.algorithm.name, c.genAlg.name);
    assertEquals(derived.extractable, true);
    assertEquals(derived.usages, c.publicUsages);

    const originalSpki = new Uint8Array(
      await crypto.subtle.exportKey("spki", kp.publicKey),
    );
    const derivedSpki = new Uint8Array(
      await crypto.subtle.exportKey("spki", derived),
    );
    assertEquals(derivedSpki, originalSpki);

    // Requesting an invalid public-key usage rejects with a SyntaxError.
    await assertRejects(
      () => crypto.subtle.getPublicKey(kp.privateKey, [c.badUsage]),
      DOMException,
    );

    // A public key is not valid input (must be a private key).
    await assertRejects(
      () => crypto.subtle.getPublicKey(kp.publicKey, c.publicUsages),
      DOMException,
    );
  }
});

// `getPublicKey` rejects symmetric and key-derivation algorithms with a
// NotSupportedError.
Deno.test(async function subtleGetPublicKeyNotSupported() {
  const aesKey = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );
  await assertRejects(
    () => crypto.subtle.getPublicKey(aesKey, []),
    DOMException,
  );
});
// supports() -- synchronous feature detection per
// https://wicg.github.io/webcrypto-modern-algos/#dom-subtlecrypto-supports

const supports = SubtleCrypto.supports.bind(SubtleCrypto) as (
  op: string,
  alg: unknown,
  lengthOrHash?: unknown,
) => boolean;

Deno.test(function subtleCryptoSupportsBasic() {
  // digest
  assert(supports("digest", "SHA-256"));
  assert(supports("digest", "SHA3-256"));
  assert(supports("digest", "SHA3-512"));
  assert(supports("digest", { name: "cSHAKE128", outputLength: 256 }));
  // generateKey
  assert(supports("generateKey", {
    name: "AES-GCM",
    length: 256,
  }));
  assert(supports("generateKey", "ChaCha20-Poly1305"));
  assert(supports("generateKey", "Ed25519"));
  assert(supports("generateKey", "Ed448"));
  // importKey / exportKey
  assert(supports("importKey", "HKDF"));
  assert(supports("exportKey", "AES-CBC"));
  // sign / verify
  assert(supports("sign", "Ed25519"));
  assert(supports("verify", { name: "HMAC" }));
  // (Ende only.) Ed448, from the Secure Curves draft.
  for (const op of ["sign", "verify", "importKey", "exportKey"]) {
    assert(supports(op, "Ed448"));
  }
  assert(supports("sign", { name: "Ed448", context: new Uint8Array(3) }));
  assert(supports("getPublicKey", "Ed448"));
  assertEquals(supports("deriveBits", "Ed448"), false);
});

Deno.test(function subtleCryptoSupportsPqcAlgorithms() {
  // ML-DSA
  for (const name of ["ML-DSA-44", "ML-DSA-65", "ML-DSA-87"]) {
    assert(supports("generateKey", name));
    assert(supports("sign", name));
    assert(supports("verify", name));
    assert(supports("importKey", name));
    assert(supports("exportKey", name));
    assert(supports("getPublicKey", name));
  }
  // ML-KEM
  for (const name of ["ML-KEM-512", "ML-KEM-768", "ML-KEM-1024"]) {
    assert(supports("generateKey", name));
    assert(supports("encapsulateKey", name));
    assert(supports("encapsulateBits", name));
    assert(supports("decapsulateKey", name));
    assert(supports("decapsulateBits", name));
    assert(supports("importKey", name));
    assert(supports("exportKey", name));
    assert(supports("getPublicKey", name));
  }
});

Deno.test(function subtleCryptoSupportsModernAlgorithms() {
  // ChaCha20-Poly1305 encrypt/decrypt + generateKey + importKey
  assert(supports("encrypt", "ChaCha20-Poly1305"));
  assert(supports("decrypt", "ChaCha20-Poly1305"));
  assert(supports("generateKey", "ChaCha20-Poly1305"));
  assert(supports("importKey", "ChaCha20-Poly1305"));
  // SHA-3 family digests
  assert(supports("digest", "SHA3-256"));
  assert(supports("digest", "SHA3-384"));
  assert(supports("digest", "SHA3-512"));
  // cSHAKE / TurboSHAKE XOF digests
  assert(
    supports("digest", { name: "cSHAKE128", outputLength: 256 }),
  );
  assert(
    supports("digest", { name: "TurboSHAKE128", outputLength: 256 }),
  );
  assert(
    supports("digest", { name: "KT128", outputLength: 256 }),
  );
  assert(
    supports("digest", { name: "KT256", outputLength: 512 }),
  );
  assert(supports("generateKey", { name: "KMAC128", length: 128 }));
  assert(supports("sign", { name: "KMAC128", outputLength: 256 }));
  assert(supports("verify", { name: "KMAC256", outputLength: 512 }));
  assert(supports("importKey", { name: "KMAC256", length: 256 }));
  assert(supports("exportKey", "KMAC128"));
  assert(supports("importKey", "Argon2id"));
  assert(supports("deriveBits", "Argon2id", 256));
  assert(
    supports("deriveBits", {
      name: "Argon2id",
      memory: 32,
      passes: 3,
      parallelism: 4,
      nonce: new Uint8Array(16),
    }, 256),
  );
  assert(supports("generateKey", "SLH-DSA-SHAKE-128s"));
  assert(supports("sign", { name: "SLH-DSA-SHAKE-128s" }));
  assert(supports("verify", { name: "SLH-DSA-SHAKE-128s" }));
  assert(supports("importKey", "SLH-DSA-SHAKE-128s"));
  assert(supports("exportKey", "SLH-DSA-SHAKE-128s"));
  assert(supports("getPublicKey", "SLH-DSA-SHAKE-128s"));
});

Deno.test(function subtleCryptoSupportsRejectsUnknown() {
  // Unrecognized operation
  assertEquals(supports("notARealOp", "SHA-256"), false);
  // Unrecognized algorithm
  assertEquals(supports("digest", "NOT-AN-ALG"), false);
  assertEquals(supports("generateKey", "NOT-AN-ALG"), false);
  // Algorithm not valid for the operation
  assertEquals(supports("digest", "AES-CBC"), false);
  assertEquals(supports("encrypt", "Ed25519"), false);
  assertEquals(supports("sign", "AES-GCM"), false);
  assertEquals(supports("encapsulateKey", "AES-CBC"), false);
  // getPublicKey is only supported for asymmetric algorithms; symmetric and
  // KDF algorithms (and obviously unknown algorithms) report false.
  assertEquals(supports("getPublicKey", "AES-CBC"), false);
  assertEquals(supports("getPublicKey", "HKDF"), false);
  assertEquals(supports("getPublicKey", "NOT-AN-ALG"), false);
});

Deno.test(function subtleCryptoSupportsCaseInsensitive() {
  // Algorithm name matching is case-insensitive per
  // https://w3c.github.io/webcrypto/#dfn-normalize-an-algorithm
  assert(supports("digest", "sha-256"));
  assert(supports("generateKey", "ml-dsa-65"));
  assert(supports("encapsulateBits", "ml-kem-768"));
});

// (Ende only.) `supports` mirrors the AES-GCM encrypt checks: any non-empty
// IV, and only the NIST SP 800-38D general-use tag lengths (96-128 bits).
Deno.test(function subtleCryptoSupportsAesGcmIvAndTagLength() {
  for (const ivLength of [1, 8, 12, 16, 32, 60]) {
    assert(
      supports("encrypt", { name: "AES-GCM", iv: new Uint8Array(ivLength) }),
    );
  }
  assertEquals(
    supports("encrypt", { name: "AES-GCM", iv: new Uint8Array(0) }),
    false,
  );
  for (const tagLength of [96, 104, 112, 120, 128]) {
    assert(
      supports("decrypt", {
        name: "AES-GCM",
        iv: new Uint8Array(12),
        tagLength,
      }),
    );
  }
  for (const tagLength of [32, 64, 17]) {
    assertEquals(
      supports("decrypt", {
        name: "AES-GCM",
        iv: new Uint8Array(12),
        tagLength,
      }),
      false,
    );
  }
});

// `supports` reports exactly what the AES-OCB operation accepts: a 6- to
// 15-byte nonce and a 64-, 96- or 128-bit tag.
Deno.test(function subtleCryptoSupportsAesOcbIvAndTagLength() {
  for (const ivLength of [6, 12, 15]) {
    assert(
      supports("encrypt", { name: "AES-OCB", iv: new Uint8Array(ivLength) }),
    );
  }
  for (const ivLength of [0, 5, 16]) {
    assertEquals(
      supports("encrypt", { name: "AES-OCB", iv: new Uint8Array(ivLength) }),
      false,
    );
  }
  for (const tagLength of [64, 96, 128]) {
    assert(
      supports("decrypt", {
        name: "AES-OCB",
        iv: new Uint8Array(12),
        tagLength,
      }),
    );
  }
  for (const tagLength of [32, 104, 120]) {
    assertEquals(
      supports("decrypt", {
        name: "AES-OCB",
        iv: new Uint8Array(12),
        tagLength,
      }),
      false,
    );
  }
});

// (Ende only.) AES-OCB encrypt and decrypt take a nonce of 6 to 15 bytes; the
// draft allows 0 to 15, but the ocb3 crate needs at least 6.
Deno.test(async function aesOcbNonceLength() {
  const key = await crypto.subtle.generateKey(
    { name: "AES-OCB", length: 128 },
    false,
    ["encrypt", "decrypt"],
  );
  const data = new Uint8Array(4);
  for (const length of [0, 1, 5, 16]) {
    await assertRejectsDom(
      () =>
        crypto.subtle.encrypt(
          { name: "AES-OCB", iv: new Uint8Array(length) },
          key,
          data,
        ),
      "OperationError",
      `encrypt, ${length}-byte nonce`,
    );
    await assertRejectsDom(
      () =>
        crypto.subtle.decrypt(
          { name: "AES-OCB", iv: new Uint8Array(length) },
          key,
          new Uint8Array(32),
        ),
      "OperationError",
      `decrypt, ${length}-byte nonce`,
    );
  }
  for (const length of [6, 12, 15]) {
    const iv = new Uint8Array(length);
    const ciphertext = await crypto.subtle.encrypt(
      { name: "AES-OCB", iv },
      key,
      data,
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.decrypt({ name: "AES-OCB", iv }, key, ciphertext),
      ),
      data,
    );
  }
});

Deno.test(function subtleCryptoSupportsWrapUnwrap() {
  // AES-KW supports wrapKey/unwrapKey directly.
  assert(supports("wrapKey", { name: "AES-KW", length: 256 }));
  assert(
    supports("unwrapKey", { name: "AES-KW", length: 256 }),
  );
  // wrapKey / unwrapKey also work via the encrypt / decrypt fallback path,
  // e.g. for AES-GCM and RSA-OAEP.
  assert(supports("wrapKey", { name: "AES-GCM", length: 256 }));
  assert(
    supports("unwrapKey", { name: "AES-GCM", length: 256 }),
  );
  assert(supports("wrapKey", {
    name: "RSA-OAEP",
    hash: "SHA-256",
  }));
  assert(supports("unwrapKey", {
    name: "RSA-OAEP",
    hash: "SHA-256",
  }));
});

Deno.test(function subtleCryptoSupportsAdditionalAlgorithm() {
  // deriveKey with target algorithm (the second-overload form).
  assert(supports("deriveKey", "HKDF", {
    name: "AES-GCM",
    length: 256,
  }));
  assert(supports("deriveKey", "PBKDF2", {
    name: "AES-OCB",
    length: 256,
  }));
  assert(supports("deriveKey", "PBKDF2", {
    name: "AES-CBC",
    length: 128,
  }));
  // encapsulateKey with a shared-key algorithm.
  assert(supports("encapsulateKey", "ML-KEM-768", {
    name: "AES-GCM",
    length: 256,
  }));
  // unwrapKey with target alg.
  assert(supports(
    "unwrapKey",
    { name: "AES-KW", length: 256 },
    { name: "AES-GCM", length: 256 },
  ));
  // Bad shared-key algorithm should fail.
  assertEquals(
    supports("encapsulateKey", "ML-KEM-768", "NOT-AN-ALG"),
    false,
  );
  // Bad derived-key alg should fail.
  assertEquals(
    supports("deriveKey", "HKDF", "NOT-AN-ALG"),
    false,
  );
});

Deno.test(function subtleCryptoSupportsLengthOverload() {
  // length is meaningful for deriveBits; for current impl it just doesn't
  // reject when the algorithm + operation pair is otherwise valid.
  assert(supports("deriveBits", "HKDF", 256));
  assert(supports("deriveBits", "PBKDF2", 256));
  // length on a non-derive operation is simply ignored.
  assert(supports("digest", "SHA-256", 256));
});

Deno.test(function subtleCryptoSupportsThrowsOnMissingArgs() {
  // deno-lint-ignore no-explicit-any
  const s = supports as any;
  assertThrows(() => s(), TypeError);
  assertThrows(() => s("sign"), TypeError);
});

// ML-DSA `context` (FIPS 204 §5.2 application context byte string) is bound
// into the signature: a signature made with no context must not verify under
// a non-empty one, and one made with a context must not verify without it.
Deno.test(async function subtleMlDsaContextIsBound() {
  const { publicKey, privateKey } = await crypto.subtle.generateKey(
    { name: "ML-DSA-65" },
    false,
    ["sign", "verify"],
  );
  const data = new TextEncoder().encode("hello");
  const ctx = new TextEncoder().encode("ctx");
  const plainSig = await crypto.subtle.sign(
    { name: "ML-DSA-65" },
    privateKey,
    data,
  );
  assertEquals(
    await crypto.subtle.verify(
      { name: "ML-DSA-65", context: ctx },
      publicKey,
      plainSig,
      data,
    ),
    false,
  );
  const ctxSig = await crypto.subtle.sign(
    { name: "ML-DSA-65", context: ctx },
    privateKey,
    data,
  );
  assertEquals(
    await crypto.subtle.verify(
      { name: "ML-DSA-65" },
      publicKey,
      ctxSig,
      data,
    ),
    false,
  );
});

// A JWK whose `field` getter yields the real value on the first read and
// `undefined` afterwards must be rejected with a JS error, not abort.
function jwkWithOneShotField(jwk: JsonWebKey, field: string): JsonWebKey {
  const value = (jwk as Record<string, unknown>)[field];
  let reads = 0;
  const copy: Record<string, unknown> = { ...jwk };
  delete copy[field];
  Object.defineProperty(copy, field, {
    enumerable: true,
    get() {
      return reads++ === 0 ? value : undefined;
    },
  });
  return copy as JsonWebKey;
}

Deno.test(async function importJwkPrivateFieldReadOnce() {
  const cases: [
    // deno-lint-ignore no-explicit-any
    any,
    // deno-lint-ignore no-explicit-any
    any,
    string[],
    string,
  ][] = [
    [
      {
        name: "RSASSA-PKCS1-v1_5",
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash: "SHA-256",
      },
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      ["sign"],
      "d",
    ],
    [
      { name: "ECDSA", namedCurve: "P-256" } as EcKeyImportParams,
      { name: "ECDSA", namedCurve: "P-256" },
      ["sign"],
      "d",
    ],
    [
      { name: "ML-KEM-768" },
      { name: "ML-KEM-768" },
      ["decapsulateBits"],
      "priv",
    ],
    [{ name: "ML-DSA-65" }, { name: "ML-DSA-65" }, ["sign"], "priv"],
    [
      { name: "SLH-DSA-SHAKE-128f" },
      { name: "SLH-DSA-SHAKE-128f" },
      ["sign"],
      "priv",
    ],
  ];
  for (const [genAlg, importAlg, usages, field] of cases) {
    const pair = await crypto.subtle.generateKey(
      genAlg,
      true,
      (usages.includes("decapsulateBits")
        ? ["encapsulateBits", "decapsulateBits"]
        : usages) as KeyUsage[],
    );
    const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
    const err = await assertRejects(
      () =>
        crypto.subtle.importKey(
          "jwk",
          jwkWithOneShotField(jwk, field),
          importAlg,
          true,
          usages as KeyUsage[],
        ),
      DOMException,
    );
    assertEquals(err.name, "DataError");
  }
});

const hostObjectBrand = Symbol.for("Deno.core.hostObject");

// Tries to build a CryptoKey from hand-written clone data, through the public
// structured clone brand. No registered deserializer builds keys either.
function keysFromCloneData(data: Record<string, unknown>): (() => unknown)[] {
  const snapshot = { type: "CryptoKey", ...data };
  // deno-lint-ignore no-explicit-any
  const ende = (globalThis as any).Ende;
  const internal = ende?.[ende?.internal]?.core;
  const out: (() => unknown)[] = [
    () => structuredClone({ [hostObjectBrand]: () => snapshot }),
  ];
  const deserializers = internal?.getCloneableDeserializers?.();
  if (deserializers?.CryptoKey) {
    out.push(() => deserializers.CryptoKey(snapshot));
  }
  return out;
}

const hmacAlgorithm = {
  name: "HMAC",
  hash: { name: "SHA-256" },
  length: 256,
};

const malformedKeyShapes: Record<string, Record<string, unknown>> = {
  // SeededPrivate key data on an algorithm that takes plain bytes.
  hmacWithSeededData: {
    keyType: "secret",
    extractable: true,
    usages: ["sign"],
    algorithm: hmacAlgorithm,
    keyData: { privateKey: new Uint8Array(4) },
  },
  // Plain private bytes on an algorithm that needs seeded key data.
  mlKemWithPlainPrivateData: {
    keyType: "private",
    extractable: true,
    usages: ["decapsulateBits"],
    algorithm: { name: "ML-KEM-768" },
    keyData: { type: "private", data: new Uint8Array(4) },
  },
  // Seeded key data on an EC key.
  ecdsaWithSeededData: {
    keyType: "private",
    extractable: true,
    usages: ["sign"],
    algorithm: { name: "ECDSA", namedCurve: "P-256" },
    keyData: { privateKey: new Uint8Array(4), seed: new Uint8Array(2) },
  },
  // Secret key data on an RSA key.
  rsaWithBareBytes: {
    keyType: "public",
    extractable: true,
    usages: ["verify"],
    algorithm: {
      name: "RSA-PSS",
      hash: { name: "SHA-256" },
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
    },
    keyData: new Uint8Array(3),
  },
  x25519ShortKey: {
    keyType: "private",
    extractable: true,
    usages: ["deriveBits"],
    algorithm: { name: "X25519" },
    keyData: { type: "private", data: new Uint8Array(1) },
  },
  aesCbcLengthMismatch: {
    keyType: "secret",
    extractable: true,
    usages: ["decrypt"],
    algorithm: { name: "AES-CBC", length: 999 },
    keyData: { type: "secret", data: new Uint8Array(16) },
  },
  aesCbcZeroLength: {
    keyType: "secret",
    extractable: true,
    usages: ["decrypt"],
    algorithm: { name: "AES-CBC", length: 0 },
    keyData: { type: "secret", data: new Uint8Array(16) },
  },
  aesCtrLengthMismatch: {
    keyType: "secret",
    extractable: true,
    usages: ["encrypt"],
    algorithm: { name: "AES-CTR", length: 192 },
    keyData: { type: "secret", data: new Uint8Array(16) },
  },
  usageNotValidForAlgorithm: {
    keyType: "secret",
    extractable: true,
    usages: ["encrypt"],
    algorithm: hmacAlgorithm,
    keyData: { type: "secret", data: new Uint8Array(32) },
  },
  unknownAlgorithm: {
    keyType: "secret",
    extractable: true,
    usages: [],
    algorithm: { name: "NOPE" },
    keyData: { type: "secret", data: new Uint8Array(32) },
  },
};

for (const [name, shape] of Object.entries(malformedKeyShapes)) {
  Deno.test(`malformed CryptoKey clone data is rejected: ${name}`, () => {
    for (const build of keysFromCloneData(shape)) {
      assertThrows(build);
    }
  });
}

Deno.test(async function hmacSha3KeyStructuredCloneRoundTrip() {
  const key = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA3-256" },
    true,
    ["sign", "verify"],
  );
  const clone = structuredClone(key);
  assert(clone instanceof CryptoKey);
  const data = new Uint8Array(8);
  assertEquals(
    new Uint8Array(await crypto.subtle.sign("HMAC", clone, data)),
    new Uint8Array(await crypto.subtle.sign("HMAC", key, data)),
  );
});

Deno.test(async function cryptoKeyEchoedThroughWorkerThatNeverUsesSubtle() {
  const key = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );
  const src = `self.onmessage = (e) => self.postMessage(e.data);`;
  const url = URL.createObjectURL(new Blob([src]));
  const worker = new Worker(url, { type: "module" });
  try {
    const echoed = await new Promise<CryptoKey>((resolve, reject) => {
      worker.onmessage = (e) => resolve(e.data);
      worker.onmessageerror = () => reject(new Error("messageerror"));
      worker.onerror = (e) => reject(e);
      worker.postMessage(key);
    });
    assert(echoed instanceof CryptoKey);
    assertEquals(
      new Uint8Array(await crypto.subtle.exportKey("raw", echoed)),
      new Uint8Array(await crypto.subtle.exportKey("raw", key)),
    );
  } finally {
    worker.terminate();
    URL.revokeObjectURL(url);
  }
});

// Keys keep their material in Rust. Nothing script can reach from a key gives
// it away: not the symbol properties on the key or its prototypes, not the
// functions behind them, and not the serialization helpers.

function containsBytes(haystack: Uint8Array, needle: Uint8Array): boolean {
  outer: for (let i = 0; i + needle.length <= haystack.length; i++) {
    for (let j = 0; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) continue outer;
    }
    return true;
  }
  return false;
}

function base64UrlToBytes(value: string): Uint8Array {
  const padded = value.replaceAll("-", "+").replaceAll("_", "/")
    .padEnd(Math.ceil(value.length / 4) * 4, "=");
  return Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
}

// Every byte sequence reachable from `key` through its symbol properties
// (functions are called with the key as `this`) and through the internal
// serialization helpers.
function bytesReachableFrom(key: CryptoKey): Uint8Array[] {
  const out: Uint8Array[] = [];
  const seen = new Set<unknown>();
  const walk = (value: unknown, depth: number) => {
    if (depth > 6 || value === null || seen.has(value)) return;
    if (typeof value === "function") {
      seen.add(value);
      try {
        walk(value.call(key), depth + 1);
      } catch {
        // Not callable that way.
      }
      return;
    }
    if (typeof value !== "object") return;
    seen.add(value);
    if (ArrayBuffer.isView(value)) {
      out.push(
        new Uint8Array(value.buffer, value.byteOffset, value.byteLength),
      );
      return;
    }
    if (value instanceof ArrayBuffer) {
      out.push(new Uint8Array(value));
      return;
    }
    for (const name of Reflect.ownKeys(value)) {
      try {
        walk((value as Record<string | symbol, unknown>)[name], depth + 1);
      } catch {
        // Unreadable property.
      }
    }
  };
  const brandSymbols = [Symbol.for("Deno.core.hostObject")];
  for (
    let obj: object | null = key;
    obj !== null && obj !== Object.prototype;
    obj = Object.getPrototypeOf(obj)
  ) {
    for (const sym of Object.getOwnPropertySymbols(obj)) {
      if (sym.description === "Deno.privateCustomInspect") continue;
      brandSymbols.push(sym);
    }
  }
  for (const sym of brandSymbols) {
    // deno-lint-ignore no-explicit-any
    walk((key as any)[sym], 0);
  }
  // deno-lint-ignore no-explicit-any
  const ende = (globalThis as any).Ende;
  const core = ende?.[ende?.internal]?.core;
  try {
    const serialized = core?.serialize?.(key);
    if (serialized) walk(serialized, 0);
  } catch {
    // Refusing to serialize is fine.
  }
  const deserializers = core?.getCloneableDeserializers?.();
  if (deserializers) {
    walk(deserializers.CryptoKey, 0);
    for (const fn of Object.values(deserializers)) {
      if (typeof fn !== "function") continue;
      try {
        walk(fn({ type: "CryptoKey" }), 0);
      } catch {
        // Not a key deserializer.
      }
    }
  }
  return out;
}

function assertNoneContain(chunks: Uint8Array[], needle: Uint8Array) {
  assert(needle.length >= 16);
  for (const chunk of chunks) {
    assert(
      !containsBytes(chunk, needle),
      "key material is reachable from the key",
    );
  }
}

Deno.test("key material of a non-extractable secret key is not reachable", async () => {
  const bytes = Uint8Array.from({ length: 32 }, (_, i) => (i * 7 + 3) & 0xff);
  const cases: [AlgorithmIdentifier | HmacImportParams, KeyUsage[]][] = [
    [{ name: "HMAC", hash: "SHA-256" }, ["sign", "verify"]],
    [{ name: "AES-GCM" }, ["encrypt", "decrypt"]],
    [{ name: "AES-KW" }, ["wrapKey", "unwrapKey"]],
    [{ name: "HKDF" }, ["deriveBits"]],
  ];
  for (const [algorithm, usages] of cases) {
    const key = await crypto.subtle.importKey(
      "raw",
      bytes,
      algorithm,
      false,
      usages,
    );
    assertNoneContain(bytesReachableFrom(key), bytes);
  }
});

Deno.test("key material of a non-extractable private key is not reachable", async () => {
  const pairs: [
    AlgorithmIdentifier | RsaHashedKeyGenParams | EcKeyGenParams,
    KeyUsage[],
  ][] = [
    [{ name: "ECDSA", namedCurve: "P-256" }, ["sign", "verify"]],
    [{
      name: "RSA-PSS",
      hash: "SHA-256",
      modulusLength: 1024,
      publicExponent: new Uint8Array([1, 0, 1]),
    }, ["sign", "verify"]],
    [{ name: "Ed25519" }, ["sign", "verify"]],
    [{ name: "Ed448" }, ["sign", "verify"]],
    [{ name: "X25519" }, ["deriveBits"]],
  ];
  for (const [algorithm, usages] of pairs) {
    const pair = await crypto.subtle.generateKey(
      algorithm,
      true,
      usages,
    ) as CryptoKeyPair;
    const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
    const pkcs8 = await crypto.subtle.exportKey("pkcs8", pair.privateKey);
    const key = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      algorithm as EcKeyImportParams,
      false,
      usages.filter((u) => u !== "verify"),
    );
    assertNoneContain(bytesReachableFrom(key), base64UrlToBytes(jwk.d!));
  }
});

Deno.test("a public key holds and gives only public data", async () => {
  const rsa = (name: string) => ({
    name,
    hash: "SHA-256",
    modulusLength: 1024,
    publicExponent: new Uint8Array([1, 0, 1]),
  });
  const pairs: [{ name: string; [k: string]: unknown }, KeyUsage[]][] = [
    [rsa("RSASSA-PKCS1-v1_5"), ["sign", "verify"]],
    [rsa("RSA-PSS"), ["sign", "verify"]],
    [rsa("RSA-OAEP"), ["encrypt", "decrypt"]],
    [{ name: "ECDSA", namedCurve: "P-256" }, ["sign", "verify"]],
    [{ name: "ECDSA", namedCurve: "P-384" }, ["sign", "verify"]],
    [{ name: "ECDSA", namedCurve: "P-521" }, ["sign", "verify"]],
    [{ name: "ECDH", namedCurve: "P-256" }, ["deriveBits"]],
    [{ name: "Ed25519" }, ["sign", "verify"]],
    [{ name: "Ed448" }, ["sign", "verify"]],
    [{ name: "X25519" }, ["deriveBits"]],
  ];
  for (const [algorithm, usages] of pairs) {
    const pair = await crypto.subtle.generateKey(
      algorithm,
      true,
      usages,
    ) as CryptoKeyPair;
    const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
    const privateBytes = base64UrlToBytes(jwk.d!);
    assertNoneContain(bytesReachableFrom(pair.publicKey), privateBytes);

    // The public half exports as it does when it is derived from the
    // private key.
    const derived = await crypto.subtle.getPublicKey(
      pair.privateKey,
      pair.publicKey.usages as KeyUsage[],
    );
    const formats: KeyFormat[] = ["spki", "jwk"];
    if (["Ed25519", "Ed448", "X25519"].includes(algorithm.name)) {
      formats.push("raw");
    }
    for (const format of formats) {
      assertEquals(
        await crypto.subtle.exportKey(format, pair.publicKey),
        await crypto.subtle.exportKey(format, derived),
      );
    }
    // A clone of it has no private data to import.
    const clone = structuredClone(pair.publicKey);
    await assertRejects(
      () => crypto.subtle.exportKey("pkcs8", clone),
      DOMException,
    );
  }
});

Deno.test("an EC public key exports as a raw point", async () => {
  const pair = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  const raw = new Uint8Array(
    await crypto.subtle.exportKey("raw", pair.publicKey),
  );
  assertEquals(raw.length, 65);
  assertEquals(raw[0], 4);
  const jwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
  assertEquals(raw.slice(1, 33), base64UrlToBytes(jwk.x!));
  assertEquals(raw.slice(33), base64UrlToBytes(jwk.y!));
});

Deno.test("no registered deserializer builds a CryptoKey", () => {
  // deno-lint-ignore no-explicit-any
  const ende = (globalThis as any).Ende;
  const deserializers = ende?.[ende?.internal]?.core
    ?.getCloneableDeserializers?.();
  assertEquals(deserializers?.CryptoKey, undefined);
});

Deno.test("serializing a CryptoKey to bytes is refused", async () => {
  // deno-lint-ignore no-explicit-any
  const ende = (globalThis as any).Ende;
  const core = ende?.[ende?.internal]?.core;
  const key = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  assertThrows(() => core.serialize(key), TypeError, "Cannot store");
  assertThrows(
    () => core.serialize({ nested: [key] }),
    TypeError,
    "Cannot store",
  );
});

Deno.test("clone data written by script never builds a CryptoKey", () => {
  const validSnapshots: Record<string, unknown>[] = [
    {
      keyType: "secret",
      extractable: true,
      usages: ["sign"],
      algorithm: hmacAlgorithm,
      keyData: { type: "secret", data: new Uint8Array(32) },
    },
    {
      keyType: "secret",
      extractable: true,
      usages: ["encrypt", "decrypt"],
      algorithm: { name: "AES-GCM", length: 128 },
      keyData: { type: "secret", data: new Uint8Array(16) },
    },
    {
      keyType: "private",
      extractable: true,
      usages: ["deriveBits"],
      algorithm: { name: "X25519" },
      keyData: { type: "private", data: new Uint8Array(32) },
    },
  ];
  for (const snapshot of validSnapshots) {
    for (const build of keysFromCloneData(snapshot)) {
      assertThrows(build);
    }
  }
});

Deno.test("a CryptoKey can't be transferred or cloned as a different type", async () => {
  const key = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign"],
  );
  assertThrows(
    () => structuredClone(key, { transfer: [key as unknown as Transferable] }),
    DOMException,
  );
  assertThrows(() => structuredClone(crypto.subtle), DOMException);
});

// Round trips through structuredClone and through a worker, for every
// algorithm family, extractable and not.

const rsaParams = (name: string) => ({
  name,
  hash: "SHA-256",
  modulusLength: 1024,
  publicExponent: new Uint8Array([1, 0, 1]),
});

type Probe = (
  a: CryptoKey | CryptoKeyPair,
  b: CryptoKey | CryptoKeyPair,
) => Promise<void>;

const data = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);

// `a` and `b` are the original and its clone; each probe makes the clone
// agree with the original, in both directions where the algorithm is
// randomized.
const signProbe =
  (alg: AlgorithmIdentifier | RsaPssParams | EcdsaParams): Probe =>
  async (a, b) => {
    const pa = a as CryptoKeyPair;
    const pb = b as CryptoKeyPair;
    const sigFromClone = await crypto.subtle.sign(alg, pb.privateKey, data);
    assert(await crypto.subtle.verify(alg, pa.publicKey, sigFromClone, data));
    const sigFromOriginal = await crypto.subtle.sign(alg, pa.privateKey, data);
    assert(
      await crypto.subtle.verify(alg, pb.publicKey, sigFromOriginal, data),
    );
  };

const macProbe = (alg: AlgorithmIdentifier): Probe => async (a, b) => {
  assertEquals(
    new Uint8Array(await crypto.subtle.sign(alg, a as CryptoKey, data)),
    new Uint8Array(await crypto.subtle.sign(alg, b as CryptoKey, data)),
  );
};

const aeadProbe = (
  alg: AlgorithmIdentifier & Record<string, unknown>,
): Probe =>
async (a, b) => {
  const sealed = await crypto.subtle.encrypt(alg, a as CryptoKey, data);
  assertEquals(
    new Uint8Array(await crypto.subtle.decrypt(alg, b as CryptoKey, sealed)),
    data,
  );
  const sealedByClone = await crypto.subtle.encrypt(alg, b as CryptoKey, data);
  assertEquals(
    new Uint8Array(
      await crypto.subtle.decrypt(alg, a as CryptoKey, sealedByClone),
    ),
    data,
  );
};

const deriveProbe = (alg: Record<string, unknown>): Probe => async (a, b) => {
  const pa = a as CryptoKeyPair;
  const pb = b as CryptoKeyPair;
  const expected = new Uint8Array(
    await crypto.subtle.deriveBits(
      { ...alg, public: pa.publicKey } as EcdhKeyDeriveParams,
      pa.privateKey,
      128,
    ),
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.deriveBits(
        { ...alg, public: pa.publicKey } as EcdhKeyDeriveParams,
        pb.privateKey,
        128,
      ),
    ),
    expected,
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.deriveBits(
        { ...alg, public: pb.publicKey } as EcdhKeyDeriveParams,
        pa.privateKey,
        128,
      ),
    ),
    expected,
  );
};

const kdfProbe = (alg: Record<string, unknown>): Probe => async (a, b) => {
  assertEquals(
    new Uint8Array(
      await crypto.subtle.deriveBits(
        alg as unknown as HkdfParams,
        a as CryptoKey,
        128,
      ),
    ),
    new Uint8Array(
      await crypto.subtle.deriveBits(
        alg as unknown as HkdfParams,
        b as CryptoKey,
        128,
      ),
    ),
  );
};

const oaepProbe: Probe = async (a, b) => {
  const pa = a as CryptoKeyPair;
  const pb = b as CryptoKeyPair;
  const sealed = await crypto.subtle.encrypt(
    { name: "RSA-OAEP" },
    pb.publicKey,
    data,
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.decrypt({ name: "RSA-OAEP" }, pa.privateKey, sealed),
    ),
    data,
  );
  const sealedByOriginal = await crypto.subtle.encrypt(
    { name: "RSA-OAEP" },
    pa.publicKey,
    data,
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.decrypt(
        { name: "RSA-OAEP" },
        pb.privateKey,
        sealedByOriginal,
      ),
    ),
    data,
  );
};

const kemProbe: Probe = async (a, b) => {
  const pa = a as CryptoKeyPair;
  const pb = b as CryptoKeyPair;
  const name = (pa.publicKey.algorithm as KeyAlgorithm).name;
  const enc = await crypto.subtle.encapsulateBits({ name }, pb.publicKey);
  assertEquals(
    new Uint8Array(
      await crypto.subtle.decapsulateBits(
        { name },
        pa.privateKey,
        enc.ciphertext,
      ),
    ),
    new Uint8Array(enc.sharedKey),
  );
  const encByOriginal = await crypto.subtle.encapsulateBits(
    { name },
    pa.publicKey,
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.decapsulateBits(
        { name },
        pb.privateKey,
        encByOriginal.ciphertext,
      ),
    ),
    new Uint8Array(encByOriginal.sharedKey),
  );
};

const aesUsages: KeyUsage[] = ["encrypt", "decrypt"];
const iv = new Uint8Array(16).fill(9);

const keyCases: {
  label: string;
  // Makes the key, or the pair, with the given extractability.
  make: (extractable: boolean) => Promise<CryptoKey | CryptoKeyPair>;
  probe: Probe;
}[] = [
  ...["SHA-1", "SHA-256", "SHA3-256"].map((hash) => ({
    label: `HMAC ${hash}`,
    make: (e: boolean) =>
      crypto.subtle.generateKey({ name: "HMAC", hash }, e, ["sign", "verify"]),
    probe: macProbe({ name: "HMAC" }),
  })),
  ...["AES-CBC", "AES-CTR", "AES-GCM"].flatMap((name) =>
    [128, 192, 256].map((length) => ({
      label: `${name} ${length}`,
      make: (e: boolean) =>
        crypto.subtle.generateKey({ name, length }, e, aesUsages),
      probe: aeadProbe(
        name === "AES-GCM"
          ? { name, iv: iv.slice(0, 12) }
          : name === "AES-CTR"
          ? { name, counter: iv, length: 64 }
          : { name, iv },
      ),
    }))
  ),
  {
    label: "AES-OCB",
    make: (e) =>
      crypto.subtle.generateKey({ name: "AES-OCB", length: 256 }, e, aesUsages),
    probe: aeadProbe({ name: "AES-OCB", iv: iv.slice(0, 12) }),
  },
  {
    label: "ChaCha20-Poly1305",
    make: (e) =>
      crypto.subtle.generateKey({ name: "ChaCha20-Poly1305" }, e, aesUsages),
    probe: aeadProbe({ name: "ChaCha20-Poly1305", iv: iv.slice(0, 12) }),
  },
  {
    label: "KMAC128",
    make: (e) =>
      crypto.subtle.generateKey({ name: "KMAC128" }, e, ["sign", "verify"]),
    probe: macProbe(
      { name: "KMAC128", outputLength: 128 } as AlgorithmIdentifier,
    ),
  },
  {
    label: "HKDF",
    // HKDF keys are never extractable: importKey rejects `true`.
    make: () =>
      crypto.subtle.importKey("raw", data, "HKDF", false, ["deriveBits"]),
    probe: kdfProbe({
      name: "HKDF",
      hash: "SHA-256",
      salt: data,
      info: data,
    }),
  },
  {
    label: "PBKDF2",
    // PBKDF2 keys are never extractable: importKey rejects `true`.
    make: () =>
      crypto.subtle.importKey("raw", data, "PBKDF2", false, ["deriveBits"]),
    probe: kdfProbe({
      name: "PBKDF2",
      hash: "SHA-256",
      salt: data,
      iterations: 2,
    }),
  },
  {
    label: "RSASSA-PKCS1-v1_5",
    make: (e) =>
      crypto.subtle.generateKey(rsaParams("RSASSA-PKCS1-v1_5"), e, [
        "sign",
        "verify",
      ]),
    probe: signProbe({ name: "RSASSA-PKCS1-v1_5" }),
  },
  {
    label: "RSA-PSS",
    make: (e) =>
      crypto.subtle.generateKey(rsaParams("RSA-PSS"), e, ["sign", "verify"]),
    probe: signProbe({ name: "RSA-PSS", saltLength: 16 }),
  },
  {
    label: "RSA-OAEP",
    make: (e) =>
      crypto.subtle.generateKey(rsaParams("RSA-OAEP"), e, [
        "encrypt",
        "decrypt",
      ]),
    probe: oaepProbe,
  },
  ...(["P-256", "P-384", "P-521"] as const).flatMap((namedCurve) => [
    {
      label: `ECDSA ${namedCurve}`,
      make: (e: boolean) =>
        crypto.subtle.generateKey({ name: "ECDSA", namedCurve }, e, [
          "sign",
          "verify",
        ]),
      probe: signProbe({ name: "ECDSA", hash: "SHA-256" }),
    },
    {
      label: `ECDH ${namedCurve}`,
      make: (e: boolean) =>
        crypto.subtle.generateKey({ name: "ECDH", namedCurve }, e, [
          "deriveBits",
        ]),
      probe: deriveProbe({ name: "ECDH" }),
    },
  ]),
  {
    label: "Ed25519",
    make: (e) =>
      crypto.subtle.generateKey({ name: "Ed25519" }, e, ["sign", "verify"]),
    probe: signProbe({ name: "Ed25519" }),
  },
  {
    label: "Ed448",
    make: (e) =>
      crypto.subtle.generateKey({ name: "Ed448" }, e, ["sign", "verify"]),
    probe: signProbe({ name: "Ed448" }),
  },
  {
    label: "X25519",
    make: (e) =>
      crypto.subtle.generateKey({ name: "X25519" }, e, ["deriveBits"]),
    probe: deriveProbe({ name: "X25519" }),
  },
  {
    label: "X448",
    make: (e) => crypto.subtle.generateKey({ name: "X448" }, e, ["deriveBits"]),
    probe: deriveProbe({ name: "X448" }),
  },
  ...["ML-KEM-512", "ML-KEM-768", "ML-KEM-1024"].map((name) => ({
    label: name,
    make: (e: boolean) =>
      crypto.subtle.generateKey({ name }, e, [
        "encapsulateBits",
        "decapsulateBits",
      ]),
    probe: kemProbe,
  })),
  ...["ML-DSA-44", "ML-DSA-65", "ML-DSA-87"].map((name) => ({
    label: name,
    make: (e: boolean) =>
      crypto.subtle.generateKey({ name }, e, ["sign", "verify"]),
    probe: signProbe({ name }),
  })),
  {
    label: "SLH-DSA-SHAKE-128f",
    make: (e) =>
      crypto.subtle.generateKey({ name: "SLH-DSA-SHAKE-128f" }, e, [
        "sign",
        "verify",
      ]),
    probe: signProbe({ name: "SLH-DSA-SHAKE-128f" }),
  },
];

function describeKey(key: CryptoKey): string {
  return JSON.stringify(
    [key.type, key.extractable, [...key.usages], key.algorithm],
    (_k, v) => ArrayBuffer.isView(v) ? [...new Uint8Array(v.buffer)] : v,
  );
}

async function exportedForms(key: CryptoKey): Promise<string> {
  const forms: Record<string, string> = {};
  for (const format of ["raw", "spki", "pkcs8", "jwk"] as const) {
    try {
      const out = await crypto.subtle.exportKey(format, key);
      forms[format] = JSON.stringify(
        out instanceof ArrayBuffer ? [...new Uint8Array(out)] : out,
      );
    } catch (e) {
      forms[format] = `${(e as Error).name}`;
    }
  }
  return JSON.stringify(forms);
}

async function assertSameKey(original: CryptoKey, clone: CryptoKey) {
  assert(clone instanceof CryptoKey);
  assert(clone !== original);
  assertEquals(describeKey(clone), describeKey(original));
  assertEquals(await exportedForms(clone), await exportedForms(original));
}

async function assertSameKeys(
  original: CryptoKey | CryptoKeyPair,
  clone: CryptoKey | CryptoKeyPair,
) {
  if (original instanceof CryptoKey) {
    await assertSameKey(original, clone as CryptoKey);
  } else {
    const c = clone as CryptoKeyPair;
    await assertSameKey(original.publicKey, c.publicKey);
    await assertSameKey(original.privateKey, c.privateKey);
  }
}

const keyEchoWorker = `self.onmessage = (e) => {
  const keys = e.data.flatMap((k) => k instanceof CryptoKey ? [k] : [k.publicKey, k.privateKey]);
  const ok = keys.every((k) => k instanceof CryptoKey);
  self.postMessage({ ok, keys: e.data });
};`;

for (const extractable of [true, false]) {
  Deno.test(`CryptoKeys round trip through structuredClone (extractable: ${extractable})`, async () => {
    for (const { label, make, probe } of keyCases) {
      const original = await make(extractable);
      const clone = structuredClone(original);
      try {
        await assertSameKeys(original, clone);
        await probe(original, clone);
        if (!extractable) {
          const key = original instanceof CryptoKey
            ? original
            : original.privateKey;
          await assertRejects(
            () => crypto.subtle.exportKey("jwk", structuredClone(key)),
            DOMException,
          );
        }
      } catch (e) {
        throw new Error(`${label}: ${(e as Error).message}`, { cause: e });
      }
    }
  });

  Deno.test(`CryptoKeys round trip main to worker to main (extractable: ${extractable})`, async () => {
    const originals: (CryptoKey | CryptoKeyPair)[] = [];
    for (const { make } of keyCases) originals.push(await make(extractable));
    const url = URL.createObjectURL(
      new Blob([keyEchoWorker], { type: "application/javascript" }),
    );
    const worker = new Worker(url, { type: "module" });
    try {
      const reply = await new Promise<
        { ok: boolean; keys: (CryptoKey | CryptoKeyPair)[] }
      >((resolve, reject) => {
        worker.onmessage = (e) => resolve(e.data);
        worker.onmessageerror = () => reject(new Error("messageerror"));
        worker.onerror = (e) => reject(e);
        worker.postMessage(originals);
      });
      assert(reply.ok, "the worker received CryptoKeys");
      assertEquals(reply.keys.length, originals.length);
      for (const [i, { label, probe }] of keyCases.entries()) {
        try {
          await assertSameKeys(originals[i], reply.keys[i]);
          await probe(originals[i], reply.keys[i]);
        } catch (e) {
          throw new Error(`${label}: ${(e as Error).message}`, { cause: e });
        }
      }
    } finally {
      worker.terminate();
      URL.revokeObjectURL(url);
    }
  });
}

Deno.test("a CryptoKey received by a worker is usable there", async () => {
  const key = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const url = URL.createObjectURL(
    new Blob([
      `self.onmessage = async (e) => {
        const sig = await crypto.subtle.sign("HMAC", e.data, new Uint8Array(4));
        const refused = await crypto.subtle.exportKey("raw", e.data).then(() => false, (err) => err.name);
        self.postMessage({ sig, refused, extractable: e.data.extractable });
      };`,
    ], { type: "application/javascript" }),
  );
  const worker = new Worker(url, { type: "module" });
  try {
    const reply = await new Promise<
      { sig: ArrayBuffer; refused: string; extractable: boolean }
    >((resolve) => {
      worker.onmessage = (e) => resolve(e.data);
      worker.postMessage(key);
    });
    assertEquals(reply.refused, "InvalidAccessError");
    assertEquals(reply.extractable, false);
    assertEquals(
      new Uint8Array(reply.sig),
      new Uint8Array(
        await crypto.subtle.sign("HMAC", key, new Uint8Array(4)),
      ),
    );
  } finally {
    worker.terminate();
    URL.revokeObjectURL(url);
  }
});

// Building a key, and every decision about one, must not run script that
// sits on Object.prototype, nor read back what script can reach.

// Runs `fn` with an accessor named `name` installed on Object.prototype.
async function withPrototypeAccessor<T>(
  name: string,
  accessor: { get?: () => unknown; set?: (v: unknown) => void },
  fn: () => Promise<T>,
): Promise<T> {
  Object.defineProperty(Object.prototype, name, {
    configurable: true,
    get: accessor.get ?? (() => undefined),
    set: accessor.set ?? (() => {}),
  });
  try {
    return await fn();
  } finally {
    delete (Object.prototype as Record<string, unknown>)[name];
  }
}

const prototypeSetterNames = [
  "cppgc",
  "name",
  "hash",
  "length",
  "0",
  "modulusLength",
  "namedCurve",
  "publicExponent",
];

// A setter that is installed while a key is cloned or received must neither
// run nor stop the clone. If it ran script where none may run, the whole
// process would abort, so each name runs in its own process.
for (const setterName of prototypeSetterNames) {
  Deno.test(`a key is cloned and received with a prototype setter on "${setterName}"`, async () => {
    const script = `
      const setterName = ${JSON.stringify(setterName)};
      const arm = () => Object.defineProperty(Object.prototype, setterName, {
        configurable: true,
        get() { return undefined; },
        set(_v) { globalThis.setterRan = true; },
      });
      const keys = [
        await crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
        await crypto.subtle.generateKey({ name: "RSA-PSS", hash: "SHA-256", modulusLength: 1024, publicExponent: new Uint8Array([1, 0, 1]) }, false, ["sign", "verify"]),
        await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]),
      ].flatMap((k) => k.privateKey ? [k.privateKey, k.publicKey] : [k]);

      // An inherited getter for index 0 also changes how the event code
      // reads its own empty arrays, so that name covers only the clone,
      // which is synchronous.
      const syncOnly = setterName === "0";
      arm();
      const cloned = structuredClone(keys).every((k) => k instanceof CryptoKey);
      const results = [];
      if (syncOnly) {
        delete Object.prototype[setterName];
        results.push(cloned, true, true);
      } else {
        results.push(cloned);
        const workerSource = \`
          Object.defineProperty(Object.prototype, \${JSON.stringify(setterName)}, {
            configurable: true,
            get() { return undefined; },
            set(_v) {},
          });
          self.onmessage = (e) => self.postMessage(e.data.every((k) => k instanceof CryptoKey));
        \`;
        const url = URL.createObjectURL(new Blob([workerSource], { type: "application/javascript" }));
        const worker = new Worker(url, { type: "module" });
        const { promise, resolve } = Promise.withResolvers();
        worker.onmessage = (e) => resolve(e.data);
        const { port1, port2 } = new MessageChannel();
        const received = new Promise((r) => { port2.onmessage = (e) => r(e.data); });
        port1.postMessage(keys);
        results.push((await received).every((k) => k instanceof CryptoKey));
        worker.postMessage(keys);
        results.push(await promise);
        delete Object.prototype[setterName];
        port1.close(); port2.close(); worker.terminate();
      }
      console.log(JSON.stringify([results, globalThis.setterRan === true]));
    `;
    const file = await Deno.makeTempFile({ suffix: ".js" });
    try {
      await Deno.writeTextFile(file, script);
      const out = await new Deno.Command(Deno.execPath(), {
        args: ["run", "-A", file],
        stdout: "piped",
        stderr: "piped",
      }).output();
      const stdout = new TextDecoder().decode(out.stdout).trim();
      assertEquals(
        [out.code, stdout.split("\n").at(-1)],
        [0, "[[true,true,true],false]"],
        new TextDecoder().decode(out.stderr),
      );
    } finally {
      await Deno.remove(file);
    }
  });
}

Deno.test("an accessor for cppgc on Object.prototype can't capture or swap key material", async () => {
  const secret = new Uint8Array(32).fill(0x41);
  const params = { name: "HMAC", hash: "SHA-256" };
  const seen: unknown[] = [];
  let pick: unknown = undefined;
  let setterCalls = 0;
  const exported = await withPrototypeAccessor("cppgc", {
    set: (v) => {
      setterCalls++;
      seen.push(v);
    },
    get: () => pick ?? seen.at(-1),
  }, async () => {
    await crypto.subtle.importKey("raw", secret, params, false, ["sign"]);
    pick = seen[0];
    const other = await crypto.subtle.importKey(
      "raw",
      new Uint8Array(16),
      params,
      true,
      ["sign"],
    );
    return new Uint8Array(await crypto.subtle.exportKey("raw", other));
  });
  assertEquals(setterCalls, 0);
  assertEquals(exported, new Uint8Array(16));
});

Deno.test("an accessor for an index on Object.prototype can't change a key's usages", async () => {
  const [usages, signError] = await withPrototypeAccessor("0", {
    get: () => "sign",
  }, async () => {
    const key = await crypto.subtle.importKey(
      "raw",
      new Uint8Array(32).fill(7),
      { name: "HMAC", hash: "SHA-256" },
      false,
      ["verify"],
    );
    const error = await crypto.subtle.sign("HMAC", key, new Uint8Array(1))
      .then(() => "signed", (e: Error) => e.name);
    return [JSON.stringify(key.usages), error];
  });
  assertEquals(usages, '["verify"]');
  assertEquals(signError, "InvalidAccessError");
});

Deno.test("accessors on Object.prototype can't change a key's algorithm", async () => {
  const hmacParams = { name: "HMAC", hash: "SHA-256" };
  const raw = new Uint8Array(32).fill(9);
  const message = new Uint8Array(4);
  const reference = new Uint8Array(
    await crypto.subtle.sign(
      "HMAC",
      await crypto.subtle.importKey("raw", raw, hmacParams, false, ["sign"]),
      message,
    ),
  );
  const iv = new Uint8Array(12);

  // `hash` and `name` read back from the algorithm object would pick another
  // hash or algorithm.
  const viaHash = await withPrototypeAccessor("hash", {
    get: () => ({ name: "SHA-1" }),
  }, async () => {
    const key = await crypto.subtle.importKey(
      "raw",
      raw,
      hmacParams,
      false,
      ["sign"],
    );
    return {
      hash: (key.algorithm as HmacKeyAlgorithm).hash.name,
      signature: new Uint8Array(await crypto.subtle.sign("HMAC", key, message)),
    };
  });
  assertEquals(viaHash.hash, "SHA-256");
  assertEquals(viaHash.signature, reference);

  const viaName = await withPrototypeAccessor("name", {
    get: () => "AES-CBC",
  }, async () => {
    const key = await crypto.subtle.importKey(
      "raw",
      new Uint8Array(16),
      "AES-GCM",
      false,
      ["encrypt"],
    );
    const sealed = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      key,
      message,
    ).then((c) => c.byteLength, (e: Error) => e.name);
    return { name: key.algorithm.name, sealed };
  });
  assertEquals(viaName.name, "AES-GCM");
  assertEquals(viaName.sealed, message.length + 16);

  const viaLength = await withPrototypeAccessor("length", {
    get: () => 256,
  }, async () => {
    const key = await crypto.subtle.importKey(
      "raw",
      new Uint8Array(16),
      "AES-GCM",
      false,
      ["encrypt"],
    );
    return (key.algorithm as AesKeyAlgorithm).length;
  });
  assertEquals(viaLength, 128);
});

Deno.test("results are own data properties even with setters on Object.prototype", async () => {
  const names = [
    "publicKey",
    "privateKey",
    "ciphertext",
    "sharedKey",
    "kty",
    "k",
    "key_ops",
  ];
  let setterCalls = 0;
  for (const name of names) {
    Object.defineProperty(Object.prototype, name, {
      configurable: true,
      get: () => undefined,
      set: () => {
        setterCalls++;
      },
    });
  }
  let pair: CryptoKeyPair;
  let encapsulated: { ciphertext: unknown; sharedKey: unknown };
  let jwkJson: string;
  let keyOps: unknown;
  let clonedPair: CryptoKeyPair;
  try {
    pair = await crypto.subtle.generateKey(
      { name: "ECDSA", namedCurve: "P-256" },
      true,
      [
        "sign",
        "verify",
      ],
    );
    clonedPair = structuredClone(pair);
    const kem = await crypto.subtle.generateKey({ name: "ML-KEM-512" }, true, [
      "encapsulateBits",
      "decapsulateBits",
    ]);
    encapsulated = await crypto.subtle.encapsulateBits(
      { name: "ML-KEM-512" },
      kem.publicKey,
    );
    const hmac = await crypto.subtle.generateKey(
      { name: "HMAC", hash: "SHA-256" },
      true,
      ["sign"],
    );
    const jwk = await crypto.subtle.exportKey("jwk", hmac);
    jwkJson = JSON.stringify(jwk);
    keyOps = Object.getOwnPropertyDescriptor(jwk, "key_ops")?.value;
  } finally {
    for (const name of names) {
      delete (Object.prototype as Record<string, unknown>)[name];
    }
  }
  assertEquals(setterCalls, 0);
  assert(pair.publicKey instanceof CryptoKey);
  assert(pair.privateKey instanceof CryptoKey);
  assert(clonedPair.publicKey instanceof CryptoKey);
  assert(clonedPair.privateKey instanceof CryptoKey);
  assert(encapsulated.ciphertext instanceof ArrayBuffer);
  assert(encapsulated.sharedKey instanceof ArrayBuffer);
  assert(jwkJson.includes('"kty":"oct"'));
  assert(jwkJson.includes('"k":'));
  assertEquals(keyOps, ["sign"]);
});

Deno.test("a JWK with a huge sparse key_ops is rejected quickly", async () => {
  const keyOps: string[] = [];
  keyOps.length = 2 ** 32 - 1;
  const start = performance.now();
  await assertRejects(
    () =>
      crypto.subtle.importKey(
        "jwk",
        {
          kty: "oct",
          k: "AAAAAAAAAAAAAAAAAAAAAA",
          key_ops: keyOps,
        },
        { name: "AES-GCM" },
        true,
        ["encrypt"],
      ),
    DOMException,
  );
  assert(performance.now() - start < 5000);
});

// P-256 key pair from WPT import_export/ec_importKey_failures_fixtures.js.
const p256PrivateJwk = {
  kty: "EC",
  crv: "P-256",
  x: "0hCwpvnZ8BKGgFi0P6T0cQGFQ7ugDJJQ35JXwqyuXdE",
  y: "zgN1UtSBRQzjm00QlXAbF1v6s0uObAmeGPHBmDWDYeg",
  d: "E9M6LVq_nPnrsh_4YNSu_m5W53eQ9N7ptAiE69M1ROo",
};

async function assertImportDataError(
  jwk: JsonWebKey,
  algorithm: AlgorithmIdentifier | EcKeyImportParams,
  usages: KeyUsage[],
) {
  const err = await assertRejects(
    () => crypto.subtle.importKey("jwk", jwk, algorithm, true, usages),
    DOMException,
  );
  assertEquals(err.name, "DataError");
}

// (Ende only.) JWA 6.2.1.2: "The length of this octet string MUST be the
// full size of a coordinate for the curve". Short coordinates, and long ones
// padded with leading zeros, are rejected for public and private keys.
Deno.test(async function ecJwkImportRejectsWrongCoordinateLength() {
  const x = base64UrlToBytes(p256PrivateJwk.x);
  const d = base64UrlToBytes(p256PrivateJwk.d);
  const cases: Record<string, string>[] = [
    { x: p256PrivateJwk.x.slice(0, -1) },
    { x: btoaUrlSafe(new Uint8Array([0, ...x])) },
    { y: p256PrivateJwk.y.slice(0, -1) },
    { d: btoaUrlSafe(new Uint8Array([0, ...d])) },
  ];
  for (const change of cases) {
    for (const name of ["ECDSA", "ECDH"]) {
      const usages: KeyUsage[] = name === "ECDSA" ? ["sign"] : ["deriveBits"];
      await assertImportDataError(
        { ...p256PrivateJwk, ...change },
        { name, namedCurve: "P-256" },
        usages,
      );
      if ("d" in change) continue;
      const { d: _, ...publicJwk } = { ...p256PrivateJwk, ...change };
      await assertImportDataError(
        publicJwk,
        { name, namedCurve: "P-256" },
        name === "ECDSA" ? ["verify"] : [],
      );
    }
  }
});

// (Ende only.) WebCrypto EC "import key", jwk: "If namedCurve is not equal
// to the namedCurve member of normalizedAlgorithm, throw a DataError."
Deno.test(async function ecJwkImportRejectsMissingOrWrongCrv() {
  const { crv: _, ...noCrv } = p256PrivateJwk;
  for (const name of ["ECDSA", "ECDH"]) {
    const usages: KeyUsage[] = name === "ECDSA" ? ["sign"] : ["deriveBits"];
    await assertImportDataError(noCrv, { name, namedCurve: "P-256" }, usages);
    await assertImportDataError(
      { ...p256PrivateJwk, crv: "P-384" },
      { name, namedCurve: "P-256" },
      usages,
    );
  }
});

// (Ende only.) The rsa crate refuses a two-prime private key whose larger
// prime is wider than half the modulus, rounded up; this one splits 1024 bits
// into 520 + 504. Standard tools always generate equal-width primes.
const rsaUnbalancedPrimesJwk: JsonWebKey = {
  kty: "RSA",
  n: "jD0HWck65luYAf423EDRu0cNsUe_wv3aVcV0XAIhD4-uKtl3PLP34CR6sYBPNB-27uYRgaEyTRIgkkW6ylQ8R8roVDgi3xrMAjmIuEr6XMkF5Y7lBRgiUscvkIG3x_ilGT607CmCJa9khuInkuTVyAN7OSOVnOYhcWbYv9ok4_0",
  e: "AQAB",
  d: "QnYNzMRsUI2p_Y_PyhRCEUI8P_8j5zJNTgbU_WHY7zoFrbMAKlmUKLrBFuwbHTXGiXOpakjNwO7NVuULACZpS0cw7_TSZhupyUN1VzGUJtuweilgZUqPktTFLPzmEfAk7cyrBLc7WQAZ_j3Cv6HYRmzuUqWaHgnQrq_nd2rGqsE",
  p: "wayO_c1i4y4NmHEwxMLH7Noktmr6dgDt6n1biG69wBq7NU06T6BjhT6Ht7DUPFE90DHTyt9gCtuQ-s-iOzEv_jE",
  q: "uV5IPpIzBOku2VnrZCS26T8VDxNOlhv6RdPqbpRMeEDSW3O99gO9x8v0mIV-2SvX2Ju1ENqIlZX7JoiZDFON",
  dp:
    "pl7_rtMCgbmMAEor5LqWV8bFBtc7NKdzuZ3aRYcsBZxw-UbQMprLIykmGQwUJYR8nx5Om9XrgShAkNRQvpxwZ-E",
  dq:
    "N0jxTwgXg01wlY6F7_YrP2F7DGX7uDVb7VuIvbYpIGxk0LWyYB85iM9BggO-k1LKK2Y1GHO07LgwkYuH6e85",
  qi:
    "r0Q6hldzjaNs3TDDiMwoGv2aKlKGXn9uC9FaNsctgNVWzxKA2ue-JTcW4WSU9Y4ETF36GptyfOiq4QEeTiuuSjk",
};

Deno.test(async function rsaImportRejectsUnbalancedPrimes() {
  const cases: [RsaHashedImportParams, KeyUsage[]][] = [
    [{ name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, ["sign"]],
    [{ name: "RSA-PSS", hash: "SHA-256" }, ["sign"]],
    [{ name: "RSA-OAEP", hash: "SHA-256" }, ["decrypt"]],
  ];
  for (const [algorithm, usages] of cases) {
    await assertImportDataError(rsaUnbalancedPrimesJwk, algorithm, usages);
  }
});

// (Ende only.) A private EC JWK whose x/y are not the public key of d is
// rejected rather than silently ignoring x/y.
Deno.test(async function ecJwkImportRejectsMismatchedKeyPair() {
  const other = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  const otherJwk = await crypto.subtle.exportKey("jwk", other.publicKey);
  await assertImportDataError(
    { ...p256PrivateJwk, x: otherJwk.x, y: otherJwk.y },
    { name: "ECDSA", namedCurve: "P-256" },
    ["sign"],
  );
});

const okpPrivateUsages: Record<string, KeyUsage[]> = {
  Ed25519: ["sign"],
  Ed448: ["sign"],
  X25519: ["deriveBits"],
  X448: ["deriveBits"],
};

async function generateOkpPrivateJwk(name: string): Promise<JsonWebKey> {
  const usages: KeyUsage[] = name.startsWith("Ed")
    ? ["sign", "verify"]
    : ["deriveBits"];
  const pair = await crypto.subtle.generateKey(
    { name },
    true,
    usages,
  ) as CryptoKeyPair;
  return await crypto.subtle.exportKey("jwk", pair.privateKey);
}

// (Ende only.) RFC 8037 section 2: "x" MUST be present in a private OKP JWK.
Deno.test(async function okpJwkImportRejectsMissingX() {
  for (const [name, usages] of Object.entries(okpPrivateUsages)) {
    const { kty, crv, d } = await generateOkpPrivateJwk(name);
    await assertImportDataError({ kty, crv, d }, name, usages);
  }
});

// (Ende only.) A private OKP JWK whose x is not the public key of d is
// rejected (WPT okp_importKey_failures "Invalid key pair").
Deno.test(async function okpJwkImportRejectsMismatchedX() {
  for (const [name, usages] of Object.entries(okpPrivateUsages)) {
    const jwk = await generateOkpPrivateJwk(name);
    const other = await generateOkpPrivateJwk(name);
    await assertImportDataError({ ...jwk, x: other.x }, name, usages);
    // A well-formed pair still imports.
    await crypto.subtle.importKey("jwk", jwk, name, true, usages);
  }
});

// (Ende only.) WebCrypto Ed25519 "import key", jwk: "If the alg field of jwk
// is present and is not "Ed25519" or "EdDSA", then throw a DataError." Ed448
// likewise with "Ed448" (Secure Curves draft).
Deno.test(async function ed25519JwkImportChecksAlg() {
  for (const name of ["Ed25519", "Ed448"]) {
    const jwk = await generateOkpPrivateJwk(name);
    for (const alg of [name, "EdDSA"]) {
      await crypto.subtle.importKey("jwk", { ...jwk, alg }, name, true, [
        "sign",
      ]);
    }
    const other = name === "Ed25519" ? "Ed448" : "Ed25519";
    for (
      const alg of [name.toLowerCase(), name.toUpperCase(), other, "ES256"]
    ) {
      await assertImportDataError({ ...jwk, alg }, name, ["sign"]);
    }
  }
  // X25519 import ignores alg.
  const x25519 = await generateOkpPrivateJwk("X25519");
  await crypto.subtle.importKey(
    "jwk",
    { ...x25519, alg: "this is ignored" },
    "X25519",
    true,
    ["deriveBits"],
  );
});

// (Ende only.) WebCrypto Ed25519 "export key", jwk: "Set the alg attribute
// of jwk to "Ed25519"." Ed448 sets "Ed448". X25519 and X448 exports carry no
// alg.
Deno.test(async function okpJwkExportAlg() {
  for (const name of ["Ed25519", "Ed448"] as const) {
    const pair = await crypto.subtle.generateKey(
      { name },
      true,
      ["sign", "verify"],
    );
    const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
    assertEquals(publicJwk.alg, name);
    assertEquals(publicJwk.crv, name);
    assertEquals(Object.keys(publicJwk).length, 6);
    const privateJwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
    assertEquals(privateJwk.alg, name);
    assertEquals(Object.keys(privateJwk).length, 7);
  }
  for (const name of ["X25519", "X448"]) {
    const jwk = await generateOkpPrivateJwk(name);
    assertEquals(jwk.alg, undefined);
  }
});

// Minimal DER helpers for building malformed PKCS#8 test inputs.
function derTlv(
  tag: number,
  ...parts: Uint8Array[]
): Uint8Array<ArrayBuffer> {
  const length = parts.reduce((sum, part) => sum + part.length, 0);
  const lengthBytes = [];
  for (let n = length; n > 0; n >>= 8) lengthBytes.unshift(n & 0xff);
  const header = length < 0x80
    ? [tag, length]
    : [tag, 0x80 | lengthBytes.length, ...lengthBytes];
  const out = new Uint8Array(header.length + length);
  out.set(header);
  let offset = header.length;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

// The elements (with their tag and length) inside a DER SEQUENCE or
// OCTET STRING.
function derChildren(der: Uint8Array): Uint8Array<ArrayBuffer>[] {
  const readLength = (at: number): [number, number] => {
    const first = der[at];
    if (first < 0x80) return [first, at + 1];
    let length = 0;
    for (let i = 0; i < (first & 0x7f); i++) {
      length = length * 256 + der[at + 1 + i];
    }
    return [length, at + 1 + (first & 0x7f)];
  };
  const [length, start] = readLength(1);
  const out = [];
  for (let at = start; at < start + length;) {
    const [childLength, body] = readLength(at + 1);
    out.push(der.slice(at, body + childLength));
    at = body + childLength;
  }
  return out;
}

function indexOfBytes(haystack: Uint8Array, needle: Uint8Array): number {
  outer: for (let i = 0; i <= haystack.length - needle.length; i++) {
    for (let j = 0; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) continue outer;
    }
    return i;
  }
  return -1;
}

// A OneAsymmetricKey v2 (RFC 5958) built from a v1 PKCS#8 key, carrying
// `publicKey` as its [1] field.
function pkcs8WithPublicKey(pkcs8: Uint8Array, publicKey: Uint8Array) {
  const [, algorithm, privateKey] = derChildren(pkcs8);
  return derTlv(
    0x30,
    new Uint8Array([2, 1, 1]),
    algorithm,
    privateKey,
    derTlv(0x81, new Uint8Array([0]), publicKey),
  );
}

async function assertImportFormatDataError(
  format: "raw" | "spki" | "pkcs8" | "jwk",
  keyData: BufferSource | JsonWebKey,
  algorithm: AlgorithmIdentifier | RsaHashedImportParams | EcKeyImportParams,
  usages: KeyUsage[],
) {
  const err = await assertRejects(
    () =>
      format === "jwk"
        ? crypto.subtle.importKey(
          format,
          keyData as JsonWebKey,
          algorithm,
          true,
          usages,
        )
        : crypto.subtle.importKey(
          format,
          keyData as BufferSource,
          algorithm,
          true,
          usages,
        ),
    DOMException,
  );
  assertEquals(err.name, "DataError");
}

const rsaPssGenParams = {
  name: "RSA-PSS",
  modulusLength: 2048,
  publicExponent: new Uint8Array([1, 0, 1]),
  hash: "SHA-256",
};

// (Ende only.) WebCrypto RSA "import key": "If privateKey is not a valid RSA
// private key according to [RFC3447], then throw a DataError." (jwk), and
// "if rsaPrivateKey is not a valid RSA private key according to [RFC3447],
// then throw a DataError." (pkcs8). Components from another key are rejected.
Deno.test(async function rsaPrivateKeyImportRejectsInconsistentKey() {
  const [a, b] = await Promise.all([
    crypto.subtle.generateKey(rsaPssGenParams, true, ["sign", "verify"]),
    crypto.subtle.generateKey(rsaPssGenParams, true, ["sign", "verify"]),
  ]);
  const jwkA = await crypto.subtle.exportKey("jwk", a.privateKey);
  const jwkB = await crypto.subtle.exportKey("jwk", b.privateKey);
  const algorithm = { name: "RSA-PSS", hash: "SHA-256" };
  for (const field of ["n", "d", "p", "q", "dp", "dq", "qi"] as const) {
    await assertImportFormatDataError(
      "jwk",
      { ...jwkA, [field]: jwkB[field] },
      algorithm,
      ["sign"],
    );
  }
  await assertImportFormatDataError(
    "jwk",
    { ...jwkA, e: "Aw" },
    algorithm,
    ["sign"],
  );

  const pkcs8 = new Uint8Array(
    await crypto.subtle.exportKey("pkcs8", a.privateKey),
  );
  let patched = 0;
  for (const field of ["d", "q", "dp"] as const) {
    const own = base64UrlToBytes(jwkA[field]!);
    const other = base64UrlToBytes(jwkB[field]!);
    const at = indexOfBytes(pkcs8, own);
    if (at < 0 || own.length !== other.length) continue;
    const bad = pkcs8.slice();
    bad.set(other, at);
    await assertImportFormatDataError("pkcs8", bad, algorithm, ["sign"]);
    patched++;
  }
  assert(patched > 0);
  // The untouched key still imports both ways.
  await crypto.subtle.importKey("jwk", jwkA, algorithm, true, ["sign"]);
  await crypto.subtle.importKey("pkcs8", pkcs8, algorithm, true, ["sign"]);
});

const ecCurveOids: Record<string, Uint8Array> = {
  "P-256": new Uint8Array([6, 8, 42, 134, 72, 206, 61, 3, 1, 7]),
  "P-384": new Uint8Array([6, 5, 43, 129, 4, 0, 34]),
  "P-521": new Uint8Array([6, 5, 43, 129, 4, 0, 35]),
};

// (Ende only.) EC pkcs8 import parses the inner ECPrivateKey (RFC 5915): the
// scalar must be valid for the curve, its parameters (if any) must name the
// same curve, and an embedded public key must be the key of the scalar.
Deno.test(async function ecPkcs8ImportValidatesEcPrivateKey() {
  for (
    const [namedCurve, size] of [["P-256", 32], ["P-384", 48], [
      "P-521",
      66,
    ]] as const
  ) {
    const algorithm = { name: "ECDSA", namedCurve };
    const [a, b] = await Promise.all([
      crypto.subtle.generateKey(algorithm, true, ["sign", "verify"]),
      crypto.subtle.generateKey(algorithm, true, ["sign", "verify"]),
    ]);
    const pkcs8 = new Uint8Array(
      await crypto.subtle.exportKey("pkcs8", a.privateKey),
    );
    const publicA = new Uint8Array(
      await crypto.subtle.exportKey("raw", a.publicKey),
    );
    const publicB = new Uint8Array(
      await crypto.subtle.exportKey("raw", b.publicKey),
    );

    const foreignPublic = pkcs8.slice();
    const publicAt = indexOfBytes(pkcs8, publicA);
    assert(publicAt >= 0);
    foreignPublic.set(publicB, publicAt);
    await assertImportFormatDataError("pkcs8", foreignPublic, algorithm, [
      "sign",
    ]);

    const d = base64UrlToBytes(
      (await crypto.subtle.exportKey("jwk", a.privateKey)).d!,
    );
    const dAt = indexOfBytes(pkcs8, d);
    for (const fill of [0x00, 0xff]) {
      const bad = pkcs8.slice();
      bad.fill(fill, dAt, dAt + size);
      await assertImportFormatDataError("pkcs8", bad, algorithm, ["sign"]);
    }

    const [version, algorithmId, privateKey] = derChildren(pkcs8);
    const [innerVersion, scalar, ...rest] = derChildren(
      derChildren(privateKey)[0],
    );
    const withParams = (oid: Uint8Array, ...tail: Uint8Array[]) =>
      derTlv(
        0x30,
        version,
        algorithmId,
        derTlv(
          0x04,
          derTlv(0x30, innerVersion, scalar, derTlv(0xa0, oid), ...tail),
        ),
      );
    const otherCurve = namedCurve === "P-256" ? "P-384" : "P-256";
    await assertImportFormatDataError(
      "pkcs8",
      withParams(ecCurveOids[otherCurve], ...rest),
      algorithm,
      ["sign"],
    );
    // Matching parameters, and no public key at all, still import.
    await crypto.subtle.importKey(
      "pkcs8",
      withParams(ecCurveOids[namedCurve], ...rest),
      algorithm,
      true,
      ["sign"],
    );
    await crypto.subtle.importKey(
      "pkcs8",
      derTlv(
        0x30,
        version,
        algorithmId,
        derTlv(0x04, derTlv(0x30, innerVersion, scalar)),
      ),
      algorithm,
      true,
      ["sign"],
    );
  }
});

// (Ende only.) OKP pkcs8 import requires the CurvePrivateKey OCTET STRING
// (RFC 8410 section 7) and, in a OneAsymmetricKey v2, a publicKey that is the
// key of the private key.
Deno.test(async function okpPkcs8ImportValidatesPrivateKey() {
  for (const name of ["Ed25519", "Ed448", "X25519", "X448"]) {
    const usages: KeyUsage[] = name.startsWith("Ed")
      ? ["sign"]
      : ["deriveBits"];
    const generateUsages: KeyUsage[] = name.startsWith("Ed")
      ? ["sign", "verify"]
      : ["deriveBits"];
    const [a, b] = await Promise.all([
      crypto.subtle.generateKey({ name }, true, generateUsages),
      crypto.subtle.generateKey({ name }, true, generateUsages),
    ]) as CryptoKeyPair[];
    const pkcs8 = new Uint8Array(
      await crypto.subtle.exportKey("pkcs8", a.privateKey),
    );
    const publicA = new Uint8Array(
      await crypto.subtle.exportKey("raw", a.publicKey),
    );
    const publicB = new Uint8Array(
      await crypto.subtle.exportKey("raw", b.publicKey),
    );
    await crypto.subtle.importKey(
      "pkcs8",
      pkcs8WithPublicKey(pkcs8, publicA),
      name,
      true,
      usages,
    );
    await assertImportFormatDataError(
      "pkcs8",
      pkcs8WithPublicKey(pkcs8, publicB),
      name,
      usages,
    );
    const wrongTag = pkcs8.slice();
    wrongTag[wrongTag.length - publicA.length - 2] = 0x05;
    await assertImportFormatDataError("pkcs8", wrongTag, name, usages);
  }
});

// (Ende only.) A OneAsymmetricKey v2 ML-DSA, ML-KEM or SLH-DSA key whose
// publicKey is not the key of its private key is rejected.
Deno.test(async function pqcPkcs8ImportRejectsForeignPublicKey() {
  const cases: [string, KeyUsage[], KeyUsage[]][] = [
    ["ML-DSA-44", ["sign"], ["sign", "verify"]],
    ["ML-KEM-512", ["decapsulateBits"], ["encapsulateBits", "decapsulateBits"]],
    ["SLH-DSA-SHA2-128f", ["sign"], ["sign", "verify"]],
  ];
  for (const [name, usages, generateUsages] of cases) {
    const [a, b] = await Promise.all([
      crypto.subtle.generateKey({ name }, true, generateUsages),
      crypto.subtle.generateKey({ name }, true, generateUsages),
    ]) as CryptoKeyPair[];
    const pkcs8 = new Uint8Array(
      await crypto.subtle.exportKey("pkcs8", a.privateKey),
    );
    const publicA = new Uint8Array(
      await crypto.subtle.exportKey("raw-public", a.publicKey),
    );
    const publicB = new Uint8Array(
      await crypto.subtle.exportKey("raw-public", b.publicKey),
    );
    await crypto.subtle.importKey(
      "pkcs8",
      pkcs8WithPublicKey(pkcs8, publicA),
      name,
      true,
      usages,
    );
    await assertImportFormatDataError(
      "pkcs8",
      pkcs8WithPublicKey(pkcs8, publicB),
      name,
      usages,
    );
  }
});

// (Ende only.) ECDSA P-384 signs and verifies with SHA-1, whose digest is
// shorter than half the P-384 field. The signature is from OpenSSL 3.5.
Deno.test(async function ecdsaP384Sha1SignVerify() {
  const algorithm = { name: "ECDSA", namedCurve: "P-384" };
  const params = { name: "ECDSA", hash: "SHA-1" };
  const privateKey = await crypto.subtle.importKey(
    "pkcs8",
    decodeHex(
      "3081b6020100301006072a8648ce3d020106052b8104002204819e30819b0201010430" +
        "8545d000b69a3b9c31796b215d100da112af65ef74636a59b9e4f0808397f9ad962c" +
        "a82557ec35e2a194fb60764b8224a16403620004cc849ebe0e1a534f4d59978c4ffb" +
        "054b315ac81233a6fcadbf0e0a2beee43353419561dbfa42c593e626b5d8b788271c" +
        "326ea06f6a9603fe29ca9c9fcc47d49142c5426979d3cd49edcefb4b6dc40ba7dfe1" +
        "9e07468ea95aea4cc16f2e829710",
    ),
    algorithm,
    false,
    ["sign"],
  );
  const publicKey = await crypto.subtle.importKey(
    "spki",
    decodeHex(
      "3076301006072a8648ce3d020106052b8104002203620004cc849ebe0e1a534f4d5997" +
        "8c4ffb054b315ac81233a6fcadbf0e0a2beee43353419561dbfa42c593e626b5d8b7" +
        "88271c326ea06f6a9603fe29ca9c9fcc47d49142c5426979d3cd49edcefb4b6dc40b" +
        "a7dfe19e07468ea95aea4cc16f2e829710",
    ),
    algorithm,
    false,
    ["verify"],
  );
  const data = new TextEncoder().encode("Ende P-384 SHA-1");
  const opensslSignature = decodeHex(
    "a80ace677ac23981967a2f6a2154e11f375436e99472be4a3ea417aeb1a147a44c8da39c" +
      "cc8b27b912f2f0c763d979e2221249110c2d72c2bdbf4e0c1c0c1263230d31572aa247" +
      "a4102a364e739e60b8f2622df98f991f67cd14a17c10585946",
  );
  assert(await crypto.subtle.verify(params, publicKey, opensslSignature, data));
  assert(
    !await crypto.subtle.verify(
      params,
      publicKey,
      opensslSignature,
      new TextEncoder().encode("Ende P-384 SHA-2"),
    ),
  );
  const signature = await crypto.subtle.sign(params, privateKey, data);
  assertEquals(signature.byteLength, 96);
  assert(await crypto.subtle.verify(params, publicKey, signature, data));
});

// (Ende only.) Ed25519 verify returns false when the public key or R (the
// first half of the signature) is a small-order point, even though the
// signature equation holds. Vectors 1, 2, 3 and 12 of WPT's
// sign_verify/eddsa_vectors.js; vector 3 has mixed-order points and verifies.
Deno.test(async function ed25519VerifyRejectsSmallOrderPoints() {
  const cases: [string, string, string, boolean][] = [
    [
      "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
      "9bd9f44f4dcc75bd531b56b2cd280b0bb38fc1cd6d1230e14861d861de092e79",
      "f7badec5b8abeaf699583992219b7b223f1df3fbbea919844e3f7c554a43dd43" +
      "a5bb704786be79fc476f91d3f3f89b03984d8068dcf1bb7dfc6637b45450ac04",
      false,
    ],
    [
      "f7badec5b8abeaf699583992219b7b223f1df3fbbea919844e3f7c554a43dd43",
      "aebf3f2601a0c8c5d39cc7d8911642f740b78168218da8471772b35f9d35b9ab",
      "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa" +
      "8c4bd45aecaca5b24fb97bc10ac27ac8751a7dfe1baff8b953ec9f5833ca260e",
      false,
    ],
    [
      "cdb267ce40c5cd45306fa5d2f29731459387dbf9eb933b7bd5aed9a765b88d4d",
      "9bd9f44f4dcc75bd531b56b2cd280b0bb38fc1cd6d1230e14861d861de092e79",
      "9046a64750444938de19f227bb80485e92b83fdb4b6506c160484c016cc1852f" +
      "87909e14428a7a1d62e9f22f3d3ad7802db02eb2e688b6c52fcd6648a98bd009",
      true,
    ],
    [
      "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "53656e64203130302055534420746f20416c696365",
      "a9d55260f765261eb9b84e106f665e00b867287a761990d7135963ee0a7d59dc" +
      "a5bb704786be79fc476f91d3f3f89b03984d8068dcf1bb7dfc6637b45450ac04",
      false,
    ],
  ];
  for (const [key, message, signature, verified] of cases) {
    const publicKey = await crypto.subtle.importKey(
      "raw",
      decodeHex(key),
      "Ed25519",
      false,
      ["verify"],
    );
    assertEquals(
      await crypto.subtle.verify(
        "Ed25519",
        publicKey,
        decodeHex(signature),
        decodeHex(message),
      ),
      verified,
      key,
    );
  }
});

// Ed25519 verify returns false for a public key or R encoded with y >= p
// (RFC 8032 section 5.1.3: "If the resulting value is >= p, decoding fails"),
// even though [S]B = R + [k]A holds for the decoded points. Of the 38
// encodings with y >= p, these decode to small-order points; the rest are off
// the curve or of mixed order, where no such signature can be built without
// the discrete log. The vectors were made with an independent Python
// implementation of RFC 8032; the third uses the TEST 1 key.
Deno.test(async function ed25519VerifyRejectsNonCanonicalPoints() {
  const cases: [string, string, string, string][] = [
    [
      "public key the identity, y = p + 1",
      "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "03",
      "93c9449be4e3975f799a691f11d3bdab8ac6348ba2afbdfb9310fdb6b32ebdd7" +
      "6745230100000000000000000000000000000000000000000000000000000000",
    ],
    [
      "public key of order 4, y = p",
      "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "04",
      "93c9449be4e3975f799a691f11d3bdab8ac6348ba2afbdfb9310fdb6b32ebdd7" +
      "6745230100000000000000000000000000000000000000000000000000000000",
    ],
    [
      "R the identity, y = p + 1",
      "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
      "03",
      "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f" +
      "b865b3ef667ba43743690100c5203107fb3de9c758c234830387789704586b03",
    ],
  ];
  for (const [label, key, message, signature] of cases) {
    const publicKey = await crypto.subtle.importKey(
      "raw",
      decodeHex(key),
      "Ed25519",
      false,
      ["verify"],
    );
    assertEquals(
      await crypto.subtle.verify(
        "Ed25519",
        publicKey,
        decodeHex(signature),
        decodeHex(message),
      ),
      false,
      label,
    );
  }
});

// Ed25519 still verifies RFC 8032 section 7.1 TEST 1.
Deno.test(async function ed25519VerifyRfc8032Test1() {
  const publicKey = await crypto.subtle.importKey(
    "raw",
    decodeHex(
      "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
    ),
    "Ed25519",
    false,
    ["verify"],
  );
  const signature = decodeHex(
    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
  );
  assert(
    await crypto.subtle.verify(
      "Ed25519",
      publicKey,
      signature,
      new Uint8Array(),
    ),
  );
});

// (Ende only.) ECDH, X25519 and X448 deriveBits return the first `length`
// bits of the secret when `length` isn't a multiple of 8: the unused low bits
// of the last byte are zero. ECDH and X25519 vectors are from WPT's
// derive_bits_keys/derived_bits_length_vectors.js, X448 from OpenSSL 3.5.
Deno.test(async function deriveBitsLengthNotMultipleOf8() {
  const cases: [
    AlgorithmIdentifier | EcKeyImportParams,
    string,
    string,
    string,
  ][] = [
    [
      { name: "ECDH", namedCurve: "P-256" },
      "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420" +
      "0ff74fe8f1caaf615ccef11dd935725762d9d841ecbab95eaa26447b3464f571a14403" +
      "4200048c600b2c66192d619e27d2256b3b9776b28d1e05f60deabd62ae7b9ad39de0d9" +
      "3b04666dc7770e7ecf0dd3cbcbd36edd6b5edc99510737a1ed682ecd70f40a2f",
      "3059301306072a8648ce3d020106082a8648ce3d030107034200049a7420787e5f4d69" +
      "d3e8227273016d38e0478185df7fee9c8e673ccad34f7e80fe318db6dd6b77da6320a5" +
      "f69759094417b134ef8a8b74c1650439c673005a3d",
      "0e8f3c4db1b2a283735a00dc571f1ae8971ce323fa118389cb5f41c438",
    ],
    [
      "X25519",
      "302e020100300506032b656e04220420c8838e76d057dfb7d8c95a69e138160add6373" +
      "fd71a4d276bb56e3a81b64ff61",
      "302a300506032b656e0321001cf2b1e6022ec537371ed7f53e54fa1154d83e98eb64ea" +
      "51fae5b3307cfe9706",
      "2768409dfab99ec23b8c89b93ff5880295f76176088f89e43dfebe7ea0",
    ],
    [
      "X448",
      "3046020100300506032b656f043a0438602d3a395fc5bb2c4cb975afab0154d746ec38" +
      "a60a386119111817275eabd642b932b771e98c141db3c81f3ff99782552f91e4d5cd4b" +
      "89b3",
      "3042300506032b656f033900936367d2f1964a64e5b6bf223c01718cbd0ab6c3b0a695" +
      "a4ff366d7ddb9252d8715a060ec291ceb5d1b74b94c48177746b8fe88615bdc7e9",
      "068aca26d52e4a4bc0f494ec5a97d749fae6f60377f6c2e20b9dfa9bd0",
    ],
  ];
  for (const [algorithm, pkcs8, spki, expected] of cases) {
    const privateKey = await crypto.subtle.importKey(
      "pkcs8",
      decodeHex(pkcs8),
      algorithm,
      false,
      ["deriveBits"],
    );
    const publicKey = await crypto.subtle.importKey(
      "spki",
      decodeHex(spki),
      algorithm,
      false,
      [],
    );
    const name = typeof algorithm === "string" ? algorithm : algorithm.name;
    const bits = await crypto.subtle.deriveBits(
      { name, public: publicKey },
      privateKey,
      230,
    );
    assertEquals(encodeHex(new Uint8Array(bits)), expected, name);
  }
});

// (Ende only.) supports() reports false for a deriveKey or deriveBits whose
// length is longer than the secret ECDH, X25519 or X448 derive: an HMAC key
// without a length takes the hash's block size (512 or 1024 bits).
Deno.test(async function subtleCryptoSupportsDeriveLengthLimit() {
  const x25519 = await crypto.subtle.generateKey("X25519", false, [
    "deriveBits",
  ]);
  const x448 = await crypto.subtle.generateKey("X448", false, [
    "deriveBits",
  ]);
  const p256 = await crypto.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    false,
    ["deriveBits"],
  );
  const p521 = await crypto.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-521" },
    false,
    ["deriveBits"],
  );
  const x25519Alg = { name: "X25519", public: x25519.publicKey };
  const x448Alg = { name: "X448", public: x448.publicKey };
  const p256Alg = { name: "ECDH", public: p256.publicKey };
  const p521Alg = { name: "ECDH", public: p521.publicKey };
  const hmac256 = { name: "HMAC", hash: "SHA-256" };
  const hmac512 = { name: "HMAC", hash: "SHA-512" };

  assertEquals(supports("deriveKey", x25519Alg, hmac256), false);
  assertEquals(
    supports("deriveKey", x25519Alg, { ...hmac256, length: 256 }),
    true,
  );
  assertEquals(
    supports("deriveKey", x25519Alg, { name: "AES-GCM", length: 256 }),
    true,
  );
  assertEquals(supports("deriveKey", x448Alg, hmac256), false);
  assertEquals(
    supports("deriveKey", x448Alg, { ...hmac256, length: 448 }),
    true,
  );
  assertEquals(supports("deriveKey", p256Alg, hmac256), false);
  // A P-521 secret is 66 bytes, 528 bits.
  assertEquals(supports("deriveKey", p521Alg, hmac256), true);
  assertEquals(supports("deriveKey", p521Alg, hmac512), false);

  assertEquals(supports("deriveBits", x25519Alg, 256), true);
  assertEquals(supports("deriveBits", x25519Alg, 257), false);
  assertEquals(supports("deriveBits", x448Alg, 448), true);
  assertEquals(supports("deriveBits", x448Alg, 449), false);
  assertEquals(supports("deriveBits", p256Alg, 257), false);
  assertEquals(supports("deriveBits", p521Alg, 528), true);
  assertEquals(supports("deriveBits", p521Alg, 529), false);
});

// (Ende only.) The `crypto` attribute of the global object has a getter
// named "get crypto" and no setter, as Web IDL defines for a readonly
// attribute.
Deno.test(function cryptoGlobalAttributeDescriptor() {
  const desc = Object.getOwnPropertyDescriptor(globalThis, "crypto")!;
  assertEquals(desc.get?.name, "get crypto");
  assertEquals(desc.set, undefined);
  assert(desc.enumerable);
  assert(desc.configurable);
});

async function assertRejectsDom(
  fn: () => Promise<unknown>,
  name: string,
  msg?: string,
) {
  const err = await assertRejects(fn, DOMException, undefined, msg);
  assertEquals(err.name, name, msg);
}

// (Ende only.) WebCrypto RSASSA-PKCS1-v1_5 and RSA-PSS "sign": "If performing
// the operation results in an error, then throw an OperationError." A key too
// short for the hash, or a salt too long for the key, used to panic or reject
// with a plain Error.
Deno.test(async function rsaSignFailureIsOperationError() {
  const publicExponent = new Uint8Array([1, 0, 1]);
  const pkcs1 = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 512,
      publicExponent,
      hash: "SHA-512",
    },
    false,
    ["sign"],
  );
  await assertRejectsDom(
    () => crypto.subtle.sign("RSASSA-PKCS1-v1_5", pkcs1.privateKey, data),
    "OperationError",
  );
  const pss = await crypto.subtle.generateKey(
    { name: "RSA-PSS", modulusLength: 1024, publicExponent, hash: "SHA-256" },
    false,
    ["sign"],
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.sign(
        { name: "RSA-PSS", saltLength: 1000 },
        pss.privateKey,
        data,
      ),
    "OperationError",
  );
});

const fromBase64 = (s: string): Uint8Array<ArrayBuffer> =>
  Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

// SubjectPublicKeyInfo DER for an rsaEncryption key with modulus `n` and
// public exponent `e` (big-endian, no sign byte).
function rsaSpki(n: Uint8Array, e: Uint8Array): Uint8Array<ArrayBuffer> {
  const int = (v: Uint8Array) =>
    derTlv(0x02, v[0] & 0x80 ? new Uint8Array([0, ...v]) : v);
  const rsaEncryption = derTlv(
    0x06,
    new Uint8Array([0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01]),
  );
  const algorithm = derTlv(0x30, rsaEncryption, new Uint8Array([0x05, 0]));
  return derTlv(
    0x30,
    algorithm,
    derTlv(0x03, new Uint8Array([0]), derTlv(0x30, int(n), int(e))),
  );
}

const rsaUsages = (name: string, type: "public" | "private") =>
  (name === "RSA-OAEP"
    ? (type === "public" ? ["encrypt"] : ["decrypt"])
    : (type === "public" ? ["verify"] : ["sign"])) as KeyUsage[];

// (Ende only.) WebCrypto RSA "import key": "If publicKey can be determined to
// not be a valid RSA public key according to [RFC3447], then throw a
// DataError." Public keys get the rule private keys already had: odd e with
// 2 < e < 2^33 (so e = 1, an even e or e >= 2^33 is refused), at most 16384
// bits. Upstream imported these and failed at verify or encrypt.
Deno.test(async function rsaPublicKeyImportIsValidated() {
  const { publicKey } = await crypto.subtle.generateKey(
    rsaPssGenParams,
    true,
    ["sign", "verify"],
  );
  const n = base64UrlToBytes(
    (await crypto.subtle.exportKey("jwk", publicKey)).n!,
  );
  const big = new Uint8Array(2049).fill(0xff); // 16392 bits
  const cases: [string, Uint8Array, Uint8Array][] = [
    ["e = 1", n, new Uint8Array([1])],
    ["e = 2", n, new Uint8Array([2])],
    ["e = 65536", n, new Uint8Array([1, 0, 0])],
    ["e = 2^33 + 1", n, new Uint8Array([2, 0, 0, 0, 1])],
    ["16392-bit modulus", big, new Uint8Array([1, 0, 1])],
  ];
  for (const name of ["RSASSA-PKCS1-v1_5", "RSA-PSS", "RSA-OAEP"]) {
    const algorithm = { name, hash: "SHA-256" };
    const usages = rsaUsages(name, "public");
    for (const [label, modulus, e] of cases) {
      await assertRejectsDom(
        () =>
          crypto.subtle.importKey(
            "spki",
            rsaSpki(modulus, e),
            algorithm,
            true,
            usages,
          ),
        "DataError",
        `${name} spki ${label}`,
      );
      const jwk = {
        kty: "RSA",
        n: btoaUrlSafe(modulus),
        e: btoaUrlSafe(e),
      };
      await assertRejectsDom(
        () => crypto.subtle.importKey("jwk", jwk, algorithm, true, usages),
        "DataError",
        `${name} jwk ${label}`,
      );
    }
    // e = 3 is the smallest exponent allowed.
    await crypto.subtle.importKey(
      "spki",
      rsaSpki(n, new Uint8Array([3])),
      algorithm,
      true,
      usages,
    );
  }
  // unwrapKey imports through the same checks.
  const wrappingKey = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 128 },
    false,
    ["encrypt", "unwrapKey"],
  );
  const iv = new Uint8Array(12);
  const wrapped = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv },
    wrappingKey,
    new TextEncoder().encode(
      JSON.stringify({ kty: "RSA", n: btoaUrlSafe(n), e: "AQ" }),
    ),
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.unwrapKey(
        "jwk",
        wrapped,
        wrappingKey,
        { name: "AES-GCM", iv },
        { name: "RSA-PSS", hash: "SHA-256" },
        true,
        ["verify"],
      ),
    "DataError",
    "unwrapKey",
  );
  // generateKey refuses what import refuses: "If generation of the key pair
  // fails, then throw an OperationError."
  await assertRejectsDom(
    () =>
      crypto.subtle.generateKey(
        { ...rsaPssGenParams, modulusLength: 16392 },
        true,
        ["sign", "verify"],
      ),
    "OperationError",
    "generateKey 16392 bits",
  );
});

// (Ende only.) RSA keys up to 16384 bits, the browsers' limit, work for every
// operation; upstream stopped public keys at 4096 bits. Signatures and
// ciphertexts come from OpenSSL (tests/testdata/webcrypto/rsa_large_vectors.json).
Deno.test(
  { permissions: { read: true } },
  async function rsaLargeKeysMatchOpenSsl() {
    const vectors = JSON.parse(
      await Deno.readTextFile(
        "tests/testdata/webcrypto/rsa_large_vectors.json",
      ),
    );
    const message = fromBase64(vectors.message);
    for (const bits of ["rsa8192", "rsa16384"]) {
      const v = vectors[bits];
      const spki = fromBase64(v.spki);
      const pkcs1 = await crypto.subtle.importKey(
        "spki",
        spki,
        { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
        false,
        ["verify"],
      );
      assert(
        await crypto.subtle.verify(
          "RSASSA-PKCS1-v1_5",
          pkcs1,
          fromBase64(v.pkcs1Sha256),
          message,
        ),
        `${bits} PKCS1 verify`,
      );
      const oaep = await crypto.subtle.importKey(
        "spki",
        spki,
        { name: "RSA-OAEP", hash: "SHA-256" },
        false,
        ["encrypt", "wrapKey"],
      );
      const ciphertext = await crypto.subtle.encrypt("RSA-OAEP", oaep, message);
      assertEquals(ciphertext.byteLength, spki.length > 1500 ? 2048 : 1024);
      const aes = await crypto.subtle.generateKey(
        { name: "AES-GCM", length: 128 },
        true,
        ["encrypt"],
      );
      await crypto.subtle.wrapKey("raw", aes, oaep, "RSA-OAEP");
    }
    const v = vectors.rsa8192;
    const pss = await crypto.subtle.importKey(
      "spki",
      fromBase64(v.spki),
      { name: "RSA-PSS", hash: "SHA-256" },
      false,
      ["verify"],
    );
    assert(
      await crypto.subtle.verify(
        { name: "RSA-PSS", saltLength: 32 },
        pss,
        fromBase64(v.pssSha256Salt32),
        message,
      ),
      "8192 PSS verify",
    );
    const pkcs8 = fromBase64(v.pkcs8);
    const signer = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      false,
      ["sign"],
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.sign("RSASSA-PKCS1-v1_5", signer, message),
      ),
      fromBase64(v.pkcs1Sha256),
    );
    const decrypter = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "RSA-OAEP", hash: "SHA-256" },
      false,
      ["decrypt"],
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.decrypt(
          "RSA-OAEP",
          decrypter,
          fromBase64(v.oaepSha256),
        ),
      ),
      message,
    );
  },
);

// (Ende only.) Modern Algorithms in WebCrypto: SHA3-256/384/512 are digests,
// so every operation that takes a `hash` takes them. Upstream rejected them in
// RSASSA-PKCS1-v1_5, RSA-PSS, ECDSA, HKDF and PBKDF2. Expected values come
// from OpenSSL (tests/testdata/webcrypto/sha3_vectors.json).
Deno.test({ permissions: { read: true } }, async function sha3MatchesOpenSsl() {
  const vectors = JSON.parse(
    await Deno.readTextFile("tests/testdata/webcrypto/sha3_vectors.json"),
  );
  const message = fromBase64(vectors.message);
  const pem = await Deno.readTextFile(
    "tests/testdata/webcrypto/id_rsaEncryption.pem",
  );
  const pkcs8 = fromBase64(
    pem.replace(/-----[^-]+-----/g, "").replace(/\s/g, ""),
  );
  for (
    const [hash, v] of Object.entries(vectors.rsa) as [
      string,
      Record<string, string>,
    ][]
  ) {
    const pkcs1 = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "RSASSA-PKCS1-v1_5", hash },
      true,
      ["sign"],
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.sign("RSASSA-PKCS1-v1_5", pkcs1, message),
      ),
      fromBase64(v.pkcs1),
      `${hash} PKCS1 sign`,
    );
    assert(
      await crypto.subtle.verify(
        "RSASSA-PKCS1-v1_5",
        await crypto.subtle.getPublicKey(pkcs1, ["verify"]),
        fromBase64(v.pkcs1),
        message,
      ),
      `${hash} PKCS1 verify`,
    );
    const pss = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "RSA-PSS", hash },
      true,
      ["sign"],
    );
    const pssPublic: CryptoKey = await crypto.subtle.getPublicKey(pss, [
      "verify",
    ]);
    const pssParams = { name: "RSA-PSS", saltLength: 32 };
    assert(
      await crypto.subtle.verify(
        pssParams,
        pssPublic,
        fromBase64(v.pssSalt32),
        message,
      ),
      `${hash} PSS verify`,
    );
    assert(
      await crypto.subtle.verify(
        pssParams,
        pssPublic,
        await crypto.subtle.sign(pssParams, pss, message),
        message,
      ),
      `${hash} PSS sign`,
    );
    const oaep = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      { name: "RSA-OAEP", hash },
      false,
      ["decrypt"],
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.decrypt("RSA-OAEP", oaep, fromBase64(v.oaep)),
      ),
      message,
      `${hash} OAEP decrypt`,
    );
  }
  for (const v of vectors.ecdsa) {
    const key = await crypto.subtle.importKey(
      "spki",
      fromBase64(v.spki),
      { name: "ECDSA", namedCurve: v.namedCurve },
      false,
      ["verify"],
    );
    assert(
      await crypto.subtle.verify(
        { name: "ECDSA", hash: v.hash },
        key,
        fromBase64(v.signature),
        message,
      ),
      `ECDSA ${v.namedCurve} ${v.hash} verify`,
    );
    const pair = await crypto.subtle.generateKey(
      { name: "ECDSA", namedCurve: v.namedCurve },
      false,
      ["sign", "verify"],
    );
    const params = { name: "ECDSA", hash: v.hash };
    assert(
      await crypto.subtle.verify(
        params,
        pair.publicKey,
        await crypto.subtle.sign(params, pair.privateKey, message),
        message,
      ),
      `ECDSA ${v.namedCurve} ${v.hash} sign`,
    );
  }
  for (const v of vectors.hmac) {
    const key = await crypto.subtle.importKey(
      "raw",
      fromBase64(v.key),
      { name: "HMAC", hash: v.hash },
      false,
      ["sign"],
    );
    assertEquals(
      new Uint8Array(await crypto.subtle.sign("HMAC", key, message)),
      fromBase64(v.mac),
      `HMAC ${v.hash}`,
    );
  }
  // An HMAC key's default length is the hash's block size, for SHA3-N the
  // rate (1600 - 2N) bits, whether generated or derived.
  const hkdfKey = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    "HKDF",
    false,
    ["deriveKey"],
  );
  for (const [hash, length] of [[256, 1088], [384, 832], [512, 576]]) {
    const algorithm = { name: "HMAC", hash: `SHA3-${hash}` };
    const generated = await crypto.subtle.generateKey(algorithm, true, [
      "sign",
    ]) as CryptoKey;
    const derived = await crypto.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: new Uint8Array(),
        info: new Uint8Array(),
      },
      hkdfKey,
      algorithm,
      true,
      ["sign"],
    );
    for (const key of [generated, derived]) {
      assertEquals((key.algorithm as HmacKeyAlgorithm).length, length);
      assertEquals(
        (await crypto.subtle.exportKey("raw", key)).byteLength * 8,
        length,
      );
    }
  }
  for (const v of vectors.hkdf) {
    const key = await crypto.subtle.importKey(
      "raw",
      fromBase64(v.ikm),
      "HKDF",
      false,
      ["deriveBits"],
    );
    const params = {
      name: "HKDF",
      hash: v.hash,
      salt: fromBase64(v.salt),
      info: fromBase64(v.info),
    };
    assertEquals(
      new Uint8Array(await crypto.subtle.deriveBits(params, key, 800)),
      fromBase64(v.okm),
      `HKDF ${v.hash}`,
    );
    // "If L is greater than 255 * HashLen, then throw an OperationError."
    const hashLen = parseInt(v.hash.slice(5)) / 8;
    await assertRejectsDom(
      () => crypto.subtle.deriveBits(params, key, (255 * hashLen + 1) * 8),
      "OperationError",
      `HKDF ${v.hash} too long`,
    );
  }
  for (const v of vectors.pbkdf2) {
    const key = await crypto.subtle.importKey(
      "raw",
      fromBase64(v.password),
      "PBKDF2",
      false,
      ["deriveBits"],
    );
    assertEquals(
      new Uint8Array(
        await crypto.subtle.deriveBits(
          {
            name: "PBKDF2",
            hash: v.hash,
            salt: fromBase64(v.salt),
            iterations: v.iterations,
          },
          key,
          800,
        ),
      ),
      fromBase64(v.dk),
      `PBKDF2 ${v.hash}`,
    );
  }
});

// (Ende only.) WebCrypto "normalize an algorithm" normalizes a `hash` member
// as a digest algorithm: an unknown name is a NotSupportedError, and a known
// one takes its registered casing. Modern Algorithms in WebCrypto: the
// extendable-output digests (cSHAKE, TurboSHAKE, KangarooTwelve) are not
// expected to work as a `hash`, so they are refused where the key is made
// rather than when it is used. Upstream's importKey stored any string.
Deno.test(async function hashParameterMustBeUsableDigest() {
  const { publicKey } = await crypto.subtle.generateKey(
    rsaPssGenParams,
    true,
    ["sign", "verify"],
  );
  const spki = await crypto.subtle.exportKey("spki", publicKey);
  const unusable = [
    "foo",
    "cSHAKE128",
    "cSHAKE256",
    "TurboSHAKE128",
    "TurboSHAKE256",
    "KT128",
    "KT256",
  ];
  for (const hash of unusable) {
    for (const name of ["RSASSA-PKCS1-v1_5", "RSA-PSS", "RSA-OAEP"]) {
      await assertRejectsDom(
        () =>
          crypto.subtle.importKey(
            "spki",
            spki,
            { name, hash },
            true,
            rsaUsages(name, "public"),
          ),
        "NotSupportedError",
        `${name} importKey ${hash}`,
      );
      await assertRejectsDom(
        () =>
          crypto.subtle.generateKey(
            { ...rsaPssGenParams, name, hash },
            true,
            [...rsaUsages(name, "public"), ...rsaUsages(name, "private")],
          ),
        "NotSupportedError",
        `${name} generateKey ${hash}`,
      );
    }
    await assertRejectsDom(
      () =>
        crypto.subtle.importKey(
          "raw",
          new Uint8Array(16),
          { name: "HMAC", hash },
          true,
          ["sign"],
        ),
      "NotSupportedError",
      `HMAC importKey ${hash}`,
    );
    await assertRejectsDom(
      () => crypto.subtle.generateKey({ name: "HMAC", hash }, true, ["sign"]),
      "NotSupportedError",
      `HMAC generateKey ${hash}`,
    );
    assertEquals(
      supports("importKey", { name: "HMAC", hash }),
      false,
      `supports HMAC ${hash}`,
    );
  }
  const key = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    { name: "HMAC", hash: "sha3-256" },
    true,
    ["sign"],
  );
  assertEquals((key.algorithm as HmacKeyAlgorithm).hash.name, "SHA3-256");
});

// (Ende only.) WebCrypto AES-KW "wrap key": "If plaintext is not a multiple of
// 64 bits in length, then throw an OperationError." Unwrapping a ciphertext
// that isn't is an OperationError too, as for any failed Key Unwrap.
Deno.test(async function aesKwLengthIsOperationError() {
  const kek = await crypto.subtle.generateKey(
    { name: "AES-KW", length: 128 },
    false,
    ["wrapKey", "unwrapKey"],
  );
  const hmac = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(9),
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign"],
  );
  await assertRejectsDom(
    () => crypto.subtle.wrapKey("raw", hmac, kek, "AES-KW"),
    "OperationError",
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.unwrapKey(
        "raw",
        new Uint8Array(17),
        kek,
        "AES-KW",
        { name: "HMAC", hash: "SHA-256" },
        true,
        ["sign"],
      ),
    "OperationError",
  );
});

// (Ende only.) WebCrypto deriveKey normalizes derivedKeyType for "get key
// length" and rejects with that error, a NotSupportedError, when the algorithm
// has no such operation. KMAC "get key length" (modern-algos 16.7.6) has no
// error step, so a KMAC length that isn't a multiple of 8 fails later: in
// HKDF "derive bits" (OperationError) or in KMAC "import key"
// (NotSupportedError, the 16.4 note).
Deno.test(async function deriveKeyLengthErrors() {
  // Passes deliberately malformed arguments.
  // deno-lint-ignore no-explicit-any
  const subtleAny = crypto.subtle as any;
  const hkdf = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    "HKDF",
    false,
    ["deriveKey"],
  );
  const params = {
    name: "HKDF",
    hash: "SHA-256",
    salt: new Uint8Array(),
    info: new Uint8Array(),
  };
  for (
    const [derivedKeyType, usages] of [
      [{ name: "RSA-OAEP", hash: "SHA-256" }, ["encrypt"]],
      [{ name: "ECDSA", namedCurve: "P-256" }, ["sign"]],
      [{ name: "Ed25519" }, ["sign"]],
      [{ name: "Unknown" }, ["sign"]],
    ] as const
  ) {
    await assertRejectsDom(
      () => subtleAny.deriveKey(params, hkdf, derivedKeyType, false, usages),
      "NotSupportedError",
      derivedKeyType.name,
    );
  }
  await assertRejectsDom(
    () =>
      crypto.subtle.deriveKey(
        params,
        hkdf,
        { name: "KMAC128", length: 12 },
        false,
        ["sign"],
      ),
    "OperationError",
  );
  const alice = await crypto.subtle.generateKey("X25519", false, [
    "deriveKey",
  ]);
  const bob = await crypto.subtle.generateKey("X25519", false, ["deriveKey"]);
  await assertRejectsDom(
    () =>
      crypto.subtle.deriveKey(
        { name: "X25519", public: bob.publicKey },
        alice.privateKey,
        { name: "KMAC128", length: 12 },
        false,
        ["sign"],
      ),
    "NotSupportedError",
  );
});

// (Ende only.) Web IDL converts null to an empty JsonWebKey dictionary, which
// has no "kty", so importKey and unwrapKey reject with DataError.
Deno.test(async function jwkNullIsDataError() {
  // Passes deliberately malformed arguments.
  // deno-lint-ignore no-explicit-any
  const subtleAny = crypto.subtle as any;
  const algorithm = { name: "HMAC", hash: "SHA-256" };
  await assertRejectsDom(
    () => subtleAny.importKey("jwk", null, algorithm, true, ["sign"]),
    "DataError",
  );
  const kek = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 128 },
    false,
    ["encrypt", "unwrapKey"],
  );
  const iv = new Uint8Array(12);
  const wrapped = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv },
    kek,
    new TextEncoder().encode("null"),
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.unwrapKey(
        "jwk",
        wrapped,
        kek,
        { name: "AES-GCM", iv },
        algorithm,
        true,
        ["sign"],
      ),
    "DataError",
  );
});

// (Ende only.) Web IDL: converting an algorithm to its params dictionary
// throws a TypeError when a `required` member (or `name`) is missing, on every
// path that normalizes an algorithm. importKey (and the importKey
// normalization inside unwrapKey, deriveKey, encapsulateKey and
// decapsulateKey) threw DataError for RSA/HMAC `hash` and EC `namedCurve`,
// and deriveKey to AES without `length` threw OperationError.
Deno.test(async function missingRequiredMemberIsTypeError() {
  // Passes deliberately malformed arguments.
  // deno-lint-ignore no-explicit-any
  const subtleAny = crypto.subtle as any;
  const bytes = new Uint8Array(16);
  const iv = new Uint8Array(12);
  const publicExponent = new Uint8Array([1, 0, 1]);
  const rsa = await crypto.subtle.generateKey(
    { name: "RSA-PSS", modulusLength: 1024, publicExponent, hash: "SHA-256" },
    true,
    ["sign", "verify"],
  );
  const ec = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  const pair = (name: string): Promise<CryptoKeyPair> =>
    subtleAny.generateKey(
      name === "ECDH" ? { name, namedCurve: "P-256" } : { name },
      false,
      ["deriveBits"],
    );
  const secret = (format: string, name: string, usages: KeyUsage[]) =>
    crypto.subtle.importKey(
      format as "raw",
      format === "raw" && name.startsWith("AES") ? bytes : new Uint8Array(32),
      name,
      false,
      usages,
    );
  const spkiRsa = await crypto.subtle.exportKey("spki", rsa.publicKey);
  const spkiEc = await crypto.subtle.exportKey("spki", ec.publicKey);
  const hkdf = await secret("raw", "HKDF", ["deriveBits", "deriveKey"]);
  const aesGcm = await secret("raw", "AES-GCM", ["encrypt", "unwrapKey"]);
  const hkdfParams = {
    name: "HKDF",
    hash: "SHA-256",
    salt: bytes,
    info: bytes,
  };
  const mlKem = await subtleAny.generateKey({ name: "ML-KEM-768" }, false, [
    "encapsulateKey",
    "decapsulateKey",
  ]);

  // [operation, algorithm with every member, required members, call]
  type Row = [
    string,
    Record<string, unknown>,
    string[],
    (algorithm: unknown) => Promise<unknown>,
  ];
  const rows: Row[] = [];
  for (const name of ["RSASSA-PKCS1-v1_5", "RSA-PSS", "RSA-OAEP"]) {
    const [pub, priv]: KeyUsage[] = name === "RSA-OAEP"
      ? ["encrypt", "decrypt"]
      : ["verify", "sign"];
    rows.push(
      [
        "generateKey",
        { name, modulusLength: 1024, publicExponent, hash: "SHA-256" },
        ["modulusLength", "publicExponent", "hash"],
        (a) => subtleAny.generateKey(a, true, [pub, priv]),
      ],
      [
        "importKey",
        { name, hash: "SHA-256" },
        ["hash"],
        (a) => subtleAny.importKey("spki", spkiRsa, a, true, [pub]),
      ],
    );
  }
  for (const name of ["ECDSA", "ECDH"]) {
    rows.push(
      [
        "generateKey",
        { name, namedCurve: "P-256" },
        ["namedCurve"],
        (a) =>
          subtleAny.generateKey(a, true, [
            name === "ECDSA" ? "sign" : "deriveBits",
          ]),
      ],
      [
        "importKey",
        { name, namedCurve: "P-256" },
        ["namedCurve"],
        (a) =>
          subtleAny.importKey("spki", spkiEc, a, true, [
            ...(name === "ECDSA" ? ["verify"] : []),
          ]),
      ],
    );
  }
  for (const name of ["AES-CTR", "AES-CBC", "AES-GCM", "AES-KW", "AES-OCB"]) {
    rows.push(
      [
        "generateKey",
        { name, length: 128 },
        ["length"],
        (a) =>
          subtleAny.generateKey(a, true, [
            name === "AES-KW" ? "wrapKey" : "encrypt",
          ]),
      ],
      [
        "deriveKey (derivedKeyType)",
        { name, length: 128 },
        ["length"],
        (a) =>
          subtleAny.deriveKey(hkdfParams, hkdf, a, true, [
            name === "AES-KW" ? "wrapKey" : "encrypt",
          ]),
      ],
    );
  }
  const hmac = { name: "HMAC", hash: "SHA-256" };
  rows.push(
    [
      "generateKey",
      hmac,
      ["hash"],
      (a) => subtleAny.generateKey(a, true, ["sign"]),
    ],
    [
      "importKey",
      hmac,
      ["hash"],
      (a) => subtleAny.importKey("raw", bytes, a, true, ["sign"]),
    ],
    [
      "unwrapKey (unwrappedKeyAlgorithm)",
      hmac,
      ["hash"],
      (a) =>
        subtleAny.unwrapKey(
          "raw",
          new Uint8Array(32),
          aesGcm,
          { name: "AES-GCM", iv },
          a,
          true,
          ["sign"],
        ),
    ],
    [
      "deriveKey (derivedKeyType)",
      hmac,
      ["hash"],
      (a) => subtleAny.deriveKey(hkdfParams, hkdf, a, true, ["sign"]),
    ],
    [
      "encapsulateKey (sharedKeyAlgorithm)",
      hmac,
      ["hash"],
      (a) =>
        subtleAny.encapsulateKey(
          { name: "ML-KEM-768" },
          mlKem.publicKey,
          a,
          true,
          ["sign"],
        ),
    ],
    [
      "decapsulateKey (sharedKeyAlgorithm)",
      hmac,
      ["hash"],
      (a) =>
        subtleAny.decapsulateKey(
          { name: "ML-KEM-768" },
          mlKem.privateKey,
          new Uint8Array(1088),
          a,
          true,
          ["sign"],
        ),
    ],
  );
  for (const [op, call] of [["sign", 0], ["verify", 1]] as const) {
    const run = (key: CryptoKey) => (a: unknown) =>
      call === 0
        ? subtleAny.sign(a, key, bytes)
        : subtleAny.verify(a, key, new Uint8Array(128), bytes);
    const kmac = (name: string) =>
      secret("raw-secret", name, ["sign", "verify"]);
    rows.push(
      [
        op,
        { name: "RSA-PSS", saltLength: 32 },
        ["saltLength"],
        run(call === 0 ? rsa.privateKey : rsa.publicKey),
      ],
      [
        op,
        { name: "ECDSA", hash: "SHA-256" },
        ["hash"],
        run(call === 0 ? ec.privateKey : ec.publicKey),
      ],
      [
        op,
        { name: "KMAC128", outputLength: 256 },
        ["outputLength"],
        async (a) => run(await kmac("KMAC128"))(a),
      ],
      [
        op,
        { name: "KMAC256", outputLength: 256 },
        ["outputLength"],
        async (a) => run(await kmac("KMAC256"))(a),
      ],
    );
  }
  for (const op of ["encrypt", "decrypt"] as const) {
    const run = (name: string) => async (a: unknown) =>
      subtleAny[op](
        a,
        await secret(
          name === "ChaCha20-Poly1305" || name === "AES-OCB"
            ? "raw-secret"
            : "raw",
          name,
          ["encrypt", "decrypt"],
        ),
        new Uint8Array(32),
      );
    rows.push(
      [
        op,
        { name: "AES-CTR", counter: bytes, length: 64 },
        ["counter", "length"],
        run("AES-CTR"),
      ],
      [op, { name: "AES-CBC", iv: bytes }, ["iv"], run("AES-CBC")],
      [op, { name: "AES-GCM", iv }, ["iv"], run("AES-GCM")],
      [op, { name: "AES-OCB", iv }, ["iv"], run("AES-OCB")],
      [
        op,
        { name: "ChaCha20-Poly1305", iv },
        ["iv"],
        run("ChaCha20-Poly1305"),
      ],
    );
  }
  rows.push([
    "unwrapKey (unwrapAlgorithm)",
    { name: "AES-GCM", iv },
    ["iv"],
    (a) =>
      subtleAny.unwrapKey(
        "raw",
        new Uint8Array(32),
        aesGcm,
        a,
        "AES-CBC",
        true,
        ["encrypt"],
      ),
  ]);
  for (const name of ["ECDH", "X25519", "X448"]) {
    rows.push([
      "deriveBits",
      { name, public: (await pair(name)).publicKey },
      ["public"],
      async (a) => subtleAny.deriveBits(a, (await pair(name)).privateKey, 128),
    ]);
  }
  rows.push(
    [
      "deriveBits",
      hkdfParams,
      ["hash", "salt", "info"],
      (a) => subtleAny.deriveBits(a, hkdf, 128),
    ],
    [
      "deriveKey",
      hkdfParams,
      ["hash", "salt", "info"],
      (a) =>
        subtleAny.deriveKey(a, hkdf, { name: "AES-GCM", length: 128 }, true, [
          "encrypt",
        ]),
    ],
    [
      "deriveBits",
      { name: "PBKDF2", hash: "SHA-256", salt: bytes, iterations: 1 },
      ["hash", "salt", "iterations"],
      async (a) =>
        subtleAny.deriveBits(
          a,
          await secret("raw", "PBKDF2", ["deriveBits"]),
          128,
        ),
    ],
  );
  for (const name of ["Argon2d", "Argon2i", "Argon2id"]) {
    rows.push([
      "deriveBits",
      { name, nonce: bytes, parallelism: 1, memory: 8, passes: 1 },
      ["nonce", "parallelism", "memory", "passes"],
      async (a) =>
        subtleAny.deriveBits(
          a,
          await secret("raw-secret", name, ["deriveBits"]),
          128,
        ),
    ]);
  }
  for (
    const name of [
      "cSHAKE128",
      "cSHAKE256",
      "TurboSHAKE128",
      "TurboSHAKE256",
      "KT128",
      "KT256",
    ]
  ) {
    rows.push([
      "digest",
      { name, outputLength: 256 },
      ["outputLength"],
      (a) => subtleAny.digest(a, bytes),
    ]);
  }

  for (const [op, algorithm, required, call] of rows) {
    for (const member of [...required, "name"]) {
      const partial = { ...algorithm };
      delete partial[member];
      await assertRejects(
        () => call(partial),
        TypeError,
        member,
        `${op} ${algorithm.name} without '${member}'`,
      );
    }
  }
});

// (Ende only.) No specification defines a JWK `alg` for RSA or HMAC keys with
// a SHA-3 hash; upstream invented RS3-*, PS3-*, RSA-OAEP3-* and HS3-*.
// WebCrypto RSA "export key" (jwk): a hash without an `alg` mapping is a
// NotSupportedError; RSA "import key": an unknown `alg` is a DataError. HMAC
// "export key" defines no error, so the JWK carries no `alg`; HMAC "import
// key" defines no `alg` for these hashes, so a present `alg` is a DataError.
// A JWK without `alg` imports. wrapKey and unwrapKey follow export and import.
Deno.test(async function sha3JwkHasNoAlg() {
  const wrappingKey = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 128 },
    false,
    ["wrapKey", "unwrapKey", "encrypt"],
  ) as CryptoKey;
  const wrap = { name: "AES-GCM", iv: new Uint8Array(12) };
  const wrapJson = async (jwk: object) =>
    await crypto.subtle.encrypt(
      wrap,
      wrappingKey,
      new TextEncoder().encode(JSON.stringify(jwk)),
    );
  const publicExponent = new Uint8Array([1, 0, 1]);
  for (const bits of ["256", "384", "512"]) {
    const hash = `SHA3-${bits}`;
    for (
      const [name, prefix] of [
        ["RSASSA-PKCS1-v1_5", "RS3-"],
        ["RSA-PSS", "PS3-"],
        ["RSA-OAEP", "RSA-OAEP3-"],
      ]
    ) {
      const algorithm = { name, hash };
      const usages: KeyUsage[] = name === "RSA-OAEP"
        ? ["encrypt", "decrypt"]
        : ["verify", "sign"];
      const { publicKey } = await crypto.subtle.generateKey(
        { ...algorithm, modulusLength: 1024, publicExponent },
        true,
        usages,
      );
      const label = `${name} ${hash}`;
      await assertRejectsDom(
        () => crypto.subtle.exportKey("jwk", publicKey),
        "NotSupportedError",
        `${label} exportKey`,
      );
      await assertRejectsDom(
        () => crypto.subtle.wrapKey("jwk", publicKey, wrappingKey, wrap),
        "NotSupportedError",
        `${label} wrapKey`,
      );
      const spki = await crypto.subtle.exportKey("spki", publicKey);
      const jwk = await crypto.subtle.exportKey(
        "jwk",
        await crypto.subtle.importKey(
          "spki",
          spki,
          { name, hash: "SHA-256" },
          true,
          [usages[0]],
        ),
      );
      delete jwk.alg;
      delete jwk.key_ops;
      const imported = await crypto.subtle.importKey(
        "jwk",
        jwk,
        algorithm,
        true,
        [usages[0]],
      );
      assertEquals(
        (imported.algorithm as RsaHashedKeyAlgorithm).hash.name,
        hash,
      );
      await crypto.subtle.unwrapKey(
        "jwk",
        await wrapJson(jwk),
        wrappingKey,
        wrap,
        algorithm,
        true,
        [usages[0]],
      );
      const withAlg = { ...jwk, alg: prefix + bits };
      await assertRejectsDom(
        () =>
          crypto.subtle.importKey("jwk", withAlg, algorithm, true, [usages[0]]),
        "DataError",
        `${label} importKey alg ${withAlg.alg}`,
      );
      await assertRejectsDom(
        async () =>
          crypto.subtle.unwrapKey(
            "jwk",
            await wrapJson(withAlg),
            wrappingKey,
            wrap,
            algorithm,
            true,
            [usages[0]],
          ),
        "DataError",
        `${label} unwrapKey alg ${withAlg.alg}`,
      );
    }

    const algorithm = { name: "HMAC", hash };
    const key = await crypto.subtle.generateKey(algorithm, true, [
      "sign",
    ]) as CryptoKey;
    const jwk = await crypto.subtle.exportKey("jwk", key);
    assertEquals(jwk.alg, undefined, `HMAC ${hash} exportKey`);
    const wrapped = await crypto.subtle.wrapKey("jwk", key, wrappingKey, wrap);
    const unwrapped = await crypto.subtle.unwrapKey(
      "jwk",
      wrapped,
      wrappingKey,
      wrap,
      algorithm,
      true,
      ["sign"],
    );
    assertEquals(
      await crypto.subtle.exportKey("raw", unwrapped),
      await crypto.subtle.exportKey("raw", key),
    );
    for (const alg of [`HS3-${bits}`, "HS256"]) {
      await assertRejectsDom(
        () =>
          crypto.subtle.importKey("jwk", { ...jwk, alg }, algorithm, true, [
            "sign",
          ]),
        "DataError",
        `HMAC ${hash} importKey alg ${alg}`,
      );
      await assertRejectsDom(
        async () =>
          crypto.subtle.unwrapKey(
            "jwk",
            await wrapJson({ ...jwk, alg }),
            wrappingKey,
            wrap,
            algorithm,
            true,
            ["sign"],
          ),
        "DataError",
        `HMAC ${hash} unwrapKey alg ${alg}`,
      );
    }
  }
});

// (Ende only.) Ed448, from the Secure Curves in the Web Cryptography API
// draft. RFC 8032 section 7.4 test vectors "-----Blank", "-----1 octet" and
// "-----1 octet (with context)".
Deno.test(async function ed448Rfc8032Vectors() {
  const cases: [string, string, string, string, string][] = [
    [
      "6c82a562cb808d10d632be89c8513ebf6c929f34ddfa8c9f63c9960ef6e348a3" +
      "528c8a3fcc2f044e39a3fc5b94492f8f032e7549a20098f95b",
      "5fd7449b59b461fd2ce787ec616ad46a1da1342485a70e1f8a0ea75d80e96778" +
      "edf124769b46c7061bd6783df1e50f6cd1fa1abeafe8256180",
      "",
      "",
      "533a37f6bbe457251f023c0d88f976ae2dfb504a843e34d2074fd823d41a591f" +
      "2b233f034f628281f2fd7a22ddd47d7828c59bd0a21bfd3980ff0d2028d4b18a" +
      "9df63e006c5d1c2d345b925d8dc00b4104852db99ac5c7cdda8530a113a0f4db" +
      "b61149f05a7363268c71d95808ff2e652600",
    ],
    [
      "c4eab05d357007c632f3dbb48489924d552b08fe0c353a0d4a1f00acda2c463a" +
      "fbea67c5e8d2877c5e3bc397a659949ef8021e954e0a12274e",
      "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c086" +
      "6aea01eb00742802b8438ea4cb82169c235160627b4c3a9480",
      "03",
      "",
      "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f435" +
      "2541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779805e0dbcc0aae1cb" +
      "cee1afb2e027df36bc04dcecbf154336c19f0af7e0a6472905e799f1953d2a0f" +
      "f3348ab21aa4adafd1d234441cf807c03a00",
    ],
    [
      "c4eab05d357007c632f3dbb48489924d552b08fe0c353a0d4a1f00acda2c463a" +
      "fbea67c5e8d2877c5e3bc397a659949ef8021e954e0a12274e",
      "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c086" +
      "6aea01eb00742802b8438ea4cb82169c235160627b4c3a9480",
      "03",
      "666f6f",
      "d4f8f6131770dd46f40867d6fd5d5055de43541f8c5e35abbcd001b32a89f7d2" +
      "151f7647f11d8ca2ae279fb842d607217fce6e042f6815ea000c85741de5c8da" +
      "1144a6a1aba7f96de42505d7a7298524fda538fccbbb754f578c1cad10d54d0d" +
      "5428407e85dcbc98a49155c13764e66c3c00",
    ],
  ];
  for (const [secret, publicHex, message, context, signature] of cases) {
    const privateKey = await crypto.subtle.importKey(
      "jwk",
      {
        kty: "OKP",
        crv: "Ed448",
        d: btoaUrlSafe(decodeHex(secret)),
        x: btoaUrlSafe(decodeHex(publicHex)),
      },
      "Ed448",
      false,
      ["sign"],
    );
    const publicKey = await crypto.subtle.importKey(
      "raw",
      decodeHex(publicHex),
      "Ed448",
      true,
      ["verify"],
    );
    const params: Ed448Params = context === ""
      ? { name: "Ed448" }
      : { name: "Ed448", context: decodeHex(context) };
    const data = decodeHex(message);
    assertEquals(
      new Uint8Array(await crypto.subtle.sign(params, privateKey, data)),
      decodeHex(signature),
    );
    assert(
      await crypto.subtle.verify(
        params,
        publicKey,
        decodeHex(signature),
        data,
      ),
    );
    // A different context is a different signature.
    assertEquals(
      await crypto.subtle.verify(
        { name: "Ed448", context: decodeHex("626172") },
        publicKey,
        decodeHex(signature),
        data,
      ),
      false,
    );
    // The public key derived from the private key is the RFC's.
    const derived = await crypto.subtle.getPublicKey(privateKey, ["verify"]);
    assertEquals(
      new Uint8Array(await crypto.subtle.exportKey("raw", derived)),
      decodeHex(publicHex),
    );
  }
});

// (Ende only.) Ed448 keys and signatures from OpenSSL 3.5 (genpkey -algorithm
// ED448; pkeyutl -sign -rawin, with -pkeyopt context-string:Ende for the
// second signature). Ed448 signatures are deterministic, so Ende's equal
// OpenSSL's, and Ende exports the same SPKI and PKCS #8 DER.
Deno.test(async function ed448OpenSslInterop() {
  const pkcs8 = decodeHex(
    "3047020100300506032b6571043b0439a8e8614d2e85f11b947bdbc16d799d62f460" +
      "7d48b2245f1361889e7bfdfc0e183c7dbe3f388cec3c4c35f9d2b0cbd653280680bc" +
      "77c2bafb09",
  );
  const spki = decodeHex(
    "3043300506032b6571033a000a135bc9d864752d030697adb1007494c1c03c4fda26" +
      "4cc91ee187b47d328dcdb2750fefa9cde25c0dc98ba32fcb2a3f152f4659b919e0ba" +
      "80",
  );
  const data = new TextEncoder().encode("Ende Ed448 OpenSSL");
  const cases: [Ed448Params, string][] = [
    [
      { name: "Ed448" },
      "63de565d9d2a787cca86356259801662c0700cda360395c1ed71de5f601edb1d20a6" +
      "6f4dfb0f40afe75dc3804cbf2293a51d8ecd8b121e88008df11cabb23bcebef0ea30" +
      "40608536deda910947af0fa229771a55be3a5bb92c03559425d97ff2090c1a05516a" +
      "89ef96f56561643331bc0200",
    ],
    [
      { name: "Ed448", context: new TextEncoder().encode("Ende") },
      "c4be3199efce600b884c12bb0a425f940dc4ad17cf68d62cf745937d2685e3a8bcd2" +
      "07e1d426bb79a865d1d1dd922d7346ea3086188bb2b20063ae560adcd167da75a8c3" +
      "b88341deb79c402ce7621dd994116954a991f1f39cc459ae3da2c292f6d3f2b82bea" +
      "fc347004359757e466a40300",
    ],
  ];
  const privateKey = await crypto.subtle.importKey(
    "pkcs8",
    pkcs8,
    "Ed448",
    true,
    ["sign"],
  );
  const publicKey = await crypto.subtle.importKey(
    "spki",
    spki,
    "Ed448",
    true,
    ["verify"],
  );
  assertEquals(privateKey.algorithm, { name: "Ed448" });
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("pkcs8", privateKey)),
    pkcs8,
  );
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("spki", publicKey)),
    spki,
  );
  assertEquals(
    new Uint8Array(await crypto.subtle.exportKey("raw", publicKey)),
    spki.slice(-57),
  );
  for (const [params, signature] of cases) {
    assert(
      await crypto.subtle.verify(params, publicKey, decodeHex(signature), data),
    );
    assertEquals(
      new Uint8Array(await crypto.subtle.sign(params, privateKey, data)),
      decodeHex(signature),
    );
  }
});

// (Ende only.) Ed448 sign and verify: "If context has a length greater than
// 255 bytes, then throw an OperationError."
Deno.test(async function ed448ContextLength() {
  const { publicKey, privateKey } = await crypto.subtle.generateKey(
    "Ed448",
    false,
    ["sign", "verify"],
  );
  const data = new Uint8Array([1, 2, 3]);
  const longest: Ed448Params = { name: "Ed448", context: new Uint8Array(255) };
  const signature = await crypto.subtle.sign(longest, privateKey, data);
  assertEquals(signature.byteLength, 114);
  assert(await crypto.subtle.verify(longest, publicKey, signature, data));
  const tooLong: Ed448Params = { name: "Ed448", context: new Uint8Array(256) };
  await assertRejectsDom(
    () => crypto.subtle.sign(tooLong, privateKey, data),
    "OperationError",
  );
  await assertRejectsDom(
    () => crypto.subtle.verify(tooLong, publicKey, signature, data),
    "OperationError",
  );
});

// (Ende only.) Ed448 verify returns false when the public key or R (the first
// half of the signature) is a small-order or mixed-order point, or is not a
// canonical encoding (RFC 8032 section 5.2.3), even though [S]B = R + [k]A
// holds. The vectors were made with an independent Python implementation of
// RFC 8032.
Deno.test(async function ed448VerifyRejectsSmallOrderAndNonCanonicalPoints() {
  const rfcKey =
    "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c0866aea" +
    "01eb00742802b8438ea4cb82169c235160627b4c3a9480";
  const cases: [string, string, string, string][] = [
    [
      "public key (0, -1), of order 2",
      "fefffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffff" +
      "ffffffffffffffffffffffffffffffffffffffffffff00",
      "02",
      "db4baa46045dfb510bbe4083a39d10f6b59a350ea38147ff8235230a98fb0dfa1059" +
      "9cdaa4495d254d96f82d49c7669efad12b53ac6ba2fe806745230100000000000000" +
      "00000000000000000000000000000000000000000000000000000000000000000000" +
      "000000000000000000000000",
    ],
    [
      "public key the identity",
      "01000000000000000000000000000000000000000000000000000000000000000000" +
      "0000000000000000000000000000000000000000000000",
      "03",
      "24b455b9fba204aef441bf7c5c62ef094a65caf15c7eb8007dcadcf56604f205efa6" +
      "63255bb6a2dab26907d2b6389961052ed4ac53945d01006745230100000000000000" +
      "00000000000000000000000000000000000000000000000000000000000000000000" +
      "000000000000000000000000",
    ],
    [
      "R the identity",
      rfcKey,
      "03",
      "01000000000000000000000000000000000000000000000000000000000000000000" +
      "0000000000000000000000000000000000000000000000386d4cea6aa377c2f3d23b" +
      "55f9f0fcce532c9280a16d701d1855b5ab2562476d0532a54dd97899bf4811383742" +
      "d142ba5d7bbf391f801c0f00",
    ],
    [
      "public key with an unused bit set",
      rfcKey.slice(0, -2) + "81",
      "03",
      "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541" +
      "b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd77980109897beebf58a30dd7bc4" +
      "9d0c907c7f0ba328ee73c348027d093917337ad29de5b57f0925fe2c4067d72709bc" +
      "e0d4230cfe3e073237f60800",
    ],
    [
      "R with an unused bit set",
      rfcKey,
      "03",
      "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541" +
      "b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779816c374e43e6121d52ba17bd" +
      "1aaa6b37dc579406742998489bc2cd4bbb665fcd28bd78929ac425f34bd509ba26f8" +
      "9de30262cdb8ba974f012500",
    ],
    [
      "public key and R of mixed order",
      "bc45d70bcf3200ba951aceaba08132f537cb5aa26ca73fc8d405f39397673f799515" +
      "fe14ff8bd7fd47bc715b347de963dcae9f9d84b3c56b00",
      "00",
      "cae72b6eb7650d26522005beef872d7a463f7e58da6f77fa25a14300fc5e7db6b954" +
      "aa27c61be2ac0d5d967fe08996eb778d337cc1b7873b80bce93ff0077e28d50929e9" +
      "dd42ffceea4ecadfa5e801d3f382010d96cffc4bb966ce8713d41f2b47c193e7771b" +
      "c8e8044672a6223e05431800",
    ],
  ];
  for (const [label, key, message, signature] of cases) {
    const publicKey = await crypto.subtle.importKey(
      "raw",
      decodeHex(key),
      "Ed448",
      false,
      ["verify"],
    );
    assertEquals(
      await crypto.subtle.verify(
        "Ed448",
        publicKey,
        decodeHex(signature),
        decodeHex(message),
      ),
      false,
      label,
    );
  }
});

// (Ende only.) Ed448 raw, spki and pkcs8 import check lengths, the id-Ed448
// OID and the usages.
Deno.test(async function ed448ImportRejectsBadKeys() {
  const { publicKey, privateKey } = await crypto.subtle.generateKey(
    "Ed448",
    true,
    ["sign", "verify"],
  );
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", publicKey));
  assertEquals(raw.length, 57);
  for (const bad of [raw.slice(0, 56), new Uint8Array([...raw, 0])]) {
    await assertImportFormatDataError("raw", bad, "Ed448", ["verify"]);
  }
  const spki = new Uint8Array(await crypto.subtle.exportKey("spki", publicKey));
  const pkcs8 = new Uint8Array(
    await crypto.subtle.exportKey("pkcs8", privateKey),
  );
  // id-Ed448 is 1.3.101.113; 1.3.101.111 is id-X448.
  for (const [format, der] of [["spki", spki], ["pkcs8", pkcs8]] as const) {
    const oid = der.findIndex((_, i) =>
      der[i] === 0x2b && der[i + 1] === 0x65 && der[i + 2] === 0x71
    );
    const wrongOid = der.slice();
    wrongOid[oid + 2] = 0x6f;
    await assertImportFormatDataError(
      format,
      wrongOid,
      "Ed448",
      format === "spki" ? ["verify"] : ["sign"],
    );
  }
  await assertRejectsDom(
    () => crypto.subtle.importKey("raw", raw, "Ed448", true, ["sign"]),
    "SyntaxError",
  );
  await assertRejectsDom(
    () => crypto.subtle.importKey("pkcs8", pkcs8, "Ed448", true, ["verify"]),
    "SyntaxError",
  );
  await assertRejectsDom(
    () => crypto.subtle.generateKey("Ed448", true, ["deriveBits"]),
    "SyntaxError",
  );
});

// (Ende only.) WebCrypto ECDSA and ECDH "export key", jwk set no alg (an
// ECDSA key isn't bound to a hash). ECDSA import accepts "ES256", "ES384" or
// "ES512" for its curve and rejects any other; ECDH import ignores alg.
Deno.test(async function ecJwkExportHasNoAlg() {
  const curves: [string, string][] = [
    ["P-256", "ES256"],
    ["P-384", "ES384"],
    ["P-521", "ES512"],
  ];
  for (const [namedCurve, es] of curves) {
    for (const name of ["ECDSA", "ECDH"]) {
      const algorithm = { name, namedCurve };
      const usages: KeyUsage[] = name === "ECDSA"
        ? ["sign", "verify"]
        : ["deriveBits"];
      const pair = await crypto.subtle.generateKey(
        algorithm,
        true,
        usages,
      );
      const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
      const privateJwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
      assertEquals(publicJwk.alg, undefined, `${name} ${namedCurve}`);
      assertEquals(privateJwk.alg, undefined, `${name} ${namedCurve}`);
      const privateUsages: KeyUsage[] = name === "ECDSA"
        ? ["sign"]
        : ["deriveBits"];
      if (name === "ECDSA") {
        await crypto.subtle.importKey(
          "jwk",
          { ...privateJwk, alg: es },
          algorithm,
          true,
          privateUsages,
        );
        const other = es === "ES256" ? "ES384" : "ES256";
        for (const alg of [other, "ECDH-ES", "ECDH"]) {
          await assertImportDataError(
            { ...privateJwk, alg },
            algorithm,
            privateUsages,
          );
        }
      } else {
        for (const alg of ["ECDH-ES", "ECDH", "ES256"]) {
          await crypto.subtle.importKey(
            "jwk",
            { ...privateJwk, alg },
            algorithm,
            true,
            privateUsages,
          );
        }
      }
    }
  }
});

// Modern-algos draft 3.1.1: "raw" is an alias only for the algorithms in
// WebCrypto itself. AES-OCB and KMAC list "raw-secret" and "jwk" (10.4.4,
// 10.4.5, 16.7.4, 16.7.5), and Argon2 import lists only "raw-secret"
// (17.4.2); any other format is a NotSupportedError.
Deno.test(async function modernAlgorithmsRejectRawFormat() {
  const bytes = new Uint8Array(32);
  for (
    const [name, usages] of [
      ["AES-OCB", ["encrypt"]],
      ["KMAC128", ["sign"]],
      ["KMAC256", ["sign"]],
    ] as [string, KeyUsage[]][]
  ) {
    await assertRejectsDom(
      () => crypto.subtle.importKey("raw", bytes, name, true, usages),
      "NotSupportedError",
      `${name} import raw`,
    );
    const key = await crypto.subtle.importKey(
      "raw-secret",
      bytes,
      name,
      true,
      usages,
    );
    await assertRejectsDom(
      () => crypto.subtle.exportKey("raw", key),
      "NotSupportedError",
      `${name} export raw`,
    );
    assertEquals(
      new Uint8Array(await crypto.subtle.exportKey("raw-secret", key)),
      bytes,
    );
  }
  for (const name of ["Argon2d", "Argon2i", "Argon2id"]) {
    await assertRejectsDom(
      () => crypto.subtle.importKey("raw", bytes, name, false, ["deriveBits"]),
      "NotSupportedError",
      `${name} import raw`,
    );
    await crypto.subtle.importKey("raw-secret", bytes, name, false, [
      "deriveBits",
    ]);
  }
});

// Argon2 import key (modern-algos 17.4.2), HKDF import key (WebCrypto 33.4.2)
// and PBKDF2 import key (34.4.2): "If extractable is not false, then throw a
// SyntaxError."
Deno.test(async function kdfImportExtractableIsSyntaxError() {
  const bytes = new Uint8Array(16);
  for (
    const name of ["HKDF", "PBKDF2", "Argon2d", "Argon2i", "Argon2id"]
  ) {
    await assertRejectsDom(
      () =>
        crypto.subtle.importKey("raw-secret", bytes, name, true, [
          "deriveBits",
        ]),
      "SyntaxError",
      name,
    );
  }
  for (const name of ["HKDF", "PBKDF2"]) {
    await assertRejectsDom(
      () => crypto.subtle.importKey("raw", bytes, name, true, ["deriveKey"]),
      "SyntaxError",
      name,
    );
  }
});

// Modern-algos 17.4.1: "If length is null, or is less than 32 (4*8), or is
// not a multiple of 8, then throw an OperationError. If the version member of
// normalizedAlgorithm is present and is not 19 (0x13), then throw an
// OperationError." `version` is an `[EnforceRange] octet`, so 256 fails Web
// IDL conversion with a TypeError.
Deno.test(async function argon2VersionAndLength() {
  const key = await crypto.subtle.importKey(
    "raw-secret",
    new Uint8Array(8),
    "Argon2id",
    false,
    ["deriveBits"],
  );
  const params = {
    name: "Argon2id",
    nonce: new Uint8Array(16),
    parallelism: 1,
    memory: 8,
    passes: 1,
  };
  const base = new Uint8Array(
    await crypto.subtle.deriveBits(params, key, 256),
  );
  assertEquals(
    new Uint8Array(
      await crypto.subtle.deriveBits({ ...params, version: 0x13 }, key, 256),
    ),
    base,
  );
  for (const version of [0x10, 0x12, 0x14]) {
    await assertRejectsDom(
      () => crypto.subtle.deriveBits({ ...params, version }, key, 256),
      "OperationError",
      `version ${version}`,
    );
    assertEquals(
      SubtleCrypto.supports("deriveBits", { ...params, version }, 256),
      false,
    );
  }
  await assertRejects(
    () => crypto.subtle.deriveBits({ ...params, version: 256 }, key, 256),
    TypeError,
  );
  for (const length of [8, 24, 36]) {
    await assertRejectsDom(
      () => crypto.subtle.deriveBits(params, key, length),
      "OperationError",
      `length ${length}`,
    );
    assertEquals(SubtleCrypto.supports("deriveBits", params, length), false);
  }
  assertEquals(
    new Uint8Array(await crypto.subtle.deriveBits(params, key, 32))
      .byteLength,
    4,
  );
  for (
    const bad of [
      { parallelism: 0 },
      { parallelism: 2 ** 24 },
      { parallelism: 2, memory: 15 },
      { passes: 0 },
    ]
  ) {
    await assertRejectsDom(
      () => crypto.subtle.deriveBits({ ...params, ...bad }, key, 256),
      "OperationError",
      JSON.stringify(bad),
    );
    assertEquals(
      SubtleCrypto.supports("deriveBits", { ...params, ...bad }, 256),
      false,
      JSON.stringify(bad),
    );
  }
});

// Modern-algos 17.2 registers Argon2 for "get key length", and 17.4.3 says
// "Return null.", so Argon2 is a valid deriveKey target. Its import step
// still requires a non-extractable key.
Deno.test(async function argon2AsDeriveKeyTarget() {
  const alice = await crypto.subtle.generateKey("X25519", false, [
    "deriveKey",
  ]);
  const bob = await crypto.subtle.generateKey("X25519", false, ["deriveKey"]);
  const algorithm = { name: "X25519", public: bob.publicKey };
  assert(SubtleCrypto.supports("deriveKey", algorithm, "Argon2id"));
  const key = await crypto.subtle.deriveKey(
    algorithm,
    alice.privateKey,
    "Argon2id",
    false,
    ["deriveBits"],
  );
  assertEquals(key.algorithm.name, "Argon2id");
  assertEquals(key.extractable, false);
  assertEquals(key.usages, ["deriveBits"]);
  await assertRejectsDom(
    () =>
      crypto.subtle.deriveKey(
        algorithm,
        alice.privateKey,
        "Argon2id",
        true,
        ["deriveBits"],
      ),
    "SyntaxError",
  );
});

// Modern-algos 10.3: AeadParams has `required BufferSource iv` and
// `[EnforceRange] octet tagLength`, and WebCrypto's AesGcmParams and
// AesCtrParams use `[EnforceRange] octet` for `tagLength` and `length`. A
// missing `iv` or an out-of-range octet fails Web IDL conversion with a
// TypeError, before any key check.
Deno.test(async function aeadParamsWebIdlConversion() {
  // Passes deliberately malformed arguments.
  // deno-lint-ignore no-explicit-any
  const subtleAny = crypto.subtle as any;
  const data = new Uint8Array(32);
  const iv = new Uint8Array(12);
  const chacha = await crypto.subtle.generateKey(
    { name: "ChaCha20-Poly1305" },
    false,
    ["encrypt"],
  ) as CryptoKey;
  for (const op of ["encrypt", "decrypt"] as const) {
    // The key lacks "decrypt", so a late check would give InvalidAccessError.
    await assertRejects(
      () => subtleAny[op]({ name: "ChaCha20-Poly1305" }, chacha, data),
      TypeError,
    );
  }
  for (const name of ["AES-GCM", "AES-OCB"]) {
    const key = await crypto.subtle.generateKey(
      { name, length: 128 },
      false,
      ["encrypt", "decrypt"],
    ) as CryptoKey;
    for (const op of ["encrypt", "decrypt"] as const) {
      await assertRejects(
        () => crypto.subtle[op]({ name, iv, tagLength: 256 }, key, data),
        TypeError,
        undefined,
        `${name} ${op}`,
      );
    }
  }
  for (const op of ["encrypt", "decrypt"] as const) {
    await assertRejects(
      () =>
        subtleAny[op](
          { name: "ChaCha20-Poly1305", iv, tagLength: 384 },
          chacha,
          data,
        ),
      TypeError,
    );
  }
  const ctr = await crypto.subtle.generateKey(
    { name: "AES-CTR", length: 128 },
    false,
    ["encrypt", "decrypt"],
  ) as CryptoKey;
  for (const op of ["encrypt", "decrypt"] as const) {
    await assertRejects(
      () =>
        crypto.subtle[op](
          { name: "AES-CTR", counter: new Uint8Array(16), length: 256 },
          ctr,
          data,
        ),
      TypeError,
    );
  }
  for (const domainSeparation of [NaN, 2 ** 32 + 1, 256]) {
    await assertRejects(
      () =>
        crypto.subtle.digest(
          { name: "TurboSHAKE128", outputLength: 256, domainSeparation },
          data,
        ),
      TypeError,
      undefined,
      `domainSeparation ${domainSeparation}`,
    );
  }
});

// Modern-algos 16.3 and 16.4 notes: a byte-oriented KMAC implementation
// "should throw a NotSupportedError in the Generate Key operation (and return
// false from supports()) when length is not a multiple of 8", and the same in
// Import Key. Neither operation has a step that rejects a length of 0.
Deno.test(async function kmacKeyLengthSteps() {
  for (const name of ["KMAC128", "KMAC256"]) {
    await assertRejectsDom(
      () => crypto.subtle.generateKey({ name, length: 12 }, true, ["sign"]),
      "NotSupportedError",
      `${name} generateKey 12`,
    );
    assertEquals(
      SubtleCrypto.supports("generateKey", { name, length: 12 }),
      false,
    );
    assert(SubtleCrypto.supports("generateKey", { name, length: 0 }));
    const empty = await crypto.subtle.generateKey(
      { name, length: 0 },
      true,
      ["sign", "verify"],
    ) as CryptoKey;
    assertEquals((empty.algorithm as KmacKeyAlgorithm).length, 0);
    assertEquals(
      (await crypto.subtle.exportKey("raw-secret", empty)).byteLength,
      0,
    );
    const params: KmacParams = { name, outputLength: 256 };
    const data = new Uint8Array([1, 2, 3]);
    const mac = await crypto.subtle.sign(params, empty, data);
    assert(await crypto.subtle.verify(params, empty, mac, data));

    // 16.7.4: a length above the data's, or at or below its length minus
    // eight, is a DataError; a length in range but not a multiple of 8 is
    // the note's NotSupportedError.
    const bytes = new Uint8Array(32);
    for (const length of [257, 248]) {
      await assertRejectsDom(
        () =>
          crypto.subtle.importKey("raw-secret", bytes, { name, length }, true, [
            "sign",
          ]),
        "DataError",
        `${name} importKey ${length}`,
      );
    }
    await assertRejectsDom(
      () =>
        crypto.subtle.importKey(
          "raw-secret",
          bytes,
          { name, length: 250 },
          true,
          ["sign"],
        ),
      "NotSupportedError",
      `${name} importKey 250`,
    );
    assertEquals(
      SubtleCrypto.supports("importKey", { name, length: 250 }),
      false,
    );
    // supports() for deriveKey checks importKey support of the derived key
    // type, parameters included (modern-algos 3.2.6).
    assertEquals(
      SubtleCrypto.supports("deriveKey", "X25519", { name, length: 12 }),
      false,
    );
    assert(SubtleCrypto.supports("deriveKey", "X25519", { name, length: 16 }));
    const imported = await crypto.subtle.importKey(
      "raw-secret",
      new Uint8Array(),
      name,
      true,
      ["sign"],
    );
    assertEquals((imported.algorithm as KmacKeyAlgorithm).length, 0);
  }
});

// WebCrypto deriveKey: "If the [[type]] internal slot of result is "secret"
// or "private" and usages is empty, then throw a SyntaxError." Modern-algos
// 3.2.1 encapsulateKey and 3.2.3 decapsulateKey: "If usages is empty, then
// throw a SyntaxError." The import step's own errors keep their class too.
Deno.test(async function derivedKeyStepsRejectWithSpecClasses() {
  const hkdf = await crypto.subtle.importKey(
    "raw",
    new Uint8Array(16),
    "HKDF",
    false,
    ["deriveKey"],
  );
  const params = {
    name: "HKDF",
    hash: "SHA-256",
    salt: new Uint8Array(),
    info: new Uint8Array(),
  };
  const aes = { name: "AES-GCM", length: 128 };
  await assertRejectsDom(
    () => crypto.subtle.deriveKey(params, hkdf, aes, true, []),
    "SyntaxError",
    "deriveKey []",
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.deriveKey(
        params,
        hkdf,
        { name: "HMAC", hash: "SHA-256" },
        true,
        ["encrypt"],
      ),
    "SyntaxError",
    "deriveKey HMAC encrypt",
  );
  const kem = await crypto.subtle.generateKey("ML-KEM-768", false, [
    "encapsulateKey",
    "encapsulateBits",
    "decapsulateKey",
  ]);
  await assertRejectsDom(
    () =>
      crypto.subtle.encapsulateKey("ML-KEM-768", kem.publicKey, aes, true, []),
    "SyntaxError",
    "encapsulateKey []",
  );
  const { ciphertext } = await crypto.subtle.encapsulateBits(
    "ML-KEM-768",
    kem.publicKey,
  );
  await assertRejectsDom(
    () =>
      crypto.subtle.decapsulateKey(
        "ML-KEM-768",
        kem.privateKey,
        ciphertext,
        aes,
        true,
        [],
      ),
    "SyntaxError",
    "decapsulateKey []",
  );
});
