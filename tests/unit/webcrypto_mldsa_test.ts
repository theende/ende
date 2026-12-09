// Copyright 2018-2026 the Deno authors. MIT license.

import {
  assert,
  assertEquals,
  assertNotEquals,
  assertRejects,
} from "./test_util.ts";

// deno-lint-ignore no-explicit-any
type AnyAlg = any;
// deno-lint-ignore no-explicit-any
type AnyKey = any;

// Cast over the static `KeyFormat` overloads so we can pass the extended
// ML-DSA formats (`raw-seed`, `raw-public`).
const exportKey = (
  format: string,
  key: CryptoKey,
): Promise<ArrayBuffer> =>
  // deno-lint-ignore no-explicit-any
  (crypto.subtle.exportKey as any)(format, key);

const importKey = (
  format: string,
  data: BufferSource,
  algorithm: AnyAlg,
  extractable: boolean,
  usages: KeyUsage[],
): Promise<CryptoKey> =>
  // deno-lint-ignore no-explicit-any
  (crypto.subtle.importKey as any)(
    format,
    data,
    algorithm,
    extractable,
    usages,
  );

const variants = [
  ["ML-DSA-44", 1312, 2560, 2420],
  ["ML-DSA-65", 1952, 4032, 3309],
  ["ML-DSA-87", 2592, 4896, 4627],
] as const;

for (const [name, pubLen, _privLen, sigLen] of variants) {
  Deno.test(`webcrypto ${name} generate/sign/verify`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    assertEquals(privateKey.type, "private");
    assertEquals(publicKey.type, "public");
    assertEquals(privateKey.algorithm.name, name);
    assertEquals(publicKey.algorithm.name, name);
    assertEquals(privateKey.usages, ["sign"]);
    assertEquals(publicKey.usages, ["verify"]);

    const data = new TextEncoder().encode("hello world");
    const sig = await crypto.subtle.sign({ name } as AnyAlg, privateKey, data);
    assertEquals(sig.byteLength, sigLen);

    const ok = await crypto.subtle.verify(
      { name } as AnyAlg,
      publicKey,
      sig,
      data,
    );
    assert(ok);

    // Bad signature.
    const bad = new Uint8Array(sig.byteLength);
    const badOk = await crypto.subtle.verify(
      { name } as AnyAlg,
      publicKey,
      bad,
      data,
    );
    assert(!badOk);

    // Mutated message should fail verification.
    const mutated = new Uint8Array(data);
    mutated[0] ^= 1;
    const ok2 = await crypto.subtle.verify(
      { name } as AnyAlg,
      publicKey,
      sig,
      mutated,
    );
    assert(!ok2);
  });

  Deno.test(`webcrypto ${name} sign with empty context`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    const data = new TextEncoder().encode("ctx payload");
    const sig = await crypto.subtle.sign(
      { name, context: new Uint8Array(0) } as AnyAlg,
      privateKey,
      data,
    );
    const ok = await crypto.subtle.verify(
      { name, context: new Uint8Array(0) } as AnyAlg,
      publicKey,
      sig,
      data,
    );
    assert(ok);
  });

  Deno.test(`webcrypto ${name} sign/verify with context`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    const data = new TextEncoder().encode("payload");
    const context = new Uint8Array([1, 2, 3]);
    const sig = await crypto.subtle.sign(
      { name, context } as AnyAlg,
      privateKey,
      data,
    );
    assertEquals(sig.byteLength, sigLen);
    assert(
      await crypto.subtle.verify(
        { name, context } as AnyAlg,
        publicKey,
        sig,
        data,
      ),
    );
    // The context is bound into the signature: a missing or different
    // context must not verify.
    assert(
      !await crypto.subtle.verify({ name } as AnyAlg, publicKey, sig, data),
    );
    assert(
      !await crypto.subtle.verify(
        { name, context: new Uint8Array([1, 2, 4]) } as AnyAlg,
        publicKey,
        sig,
        data,
      ),
    );
  });

  Deno.test(`webcrypto ${name} context longer than 255 bytes`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    const data = new TextEncoder().encode("payload");
    const context = new Uint8Array(256);
    const err = await assertRejects(
      () => crypto.subtle.sign({ name, context } as AnyAlg, privateKey, data),
      DOMException,
    );
    assertEquals(err.name, "OperationError");
    const sig = await crypto.subtle.sign({ name } as AnyAlg, privateKey, data);
    assert(
      !await crypto.subtle.verify(
        { name, context } as AnyAlg,
        publicKey,
        sig,
        data,
      ),
    );
  });

  Deno.test(`webcrypto ${name} export raw-public / raw-seed`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    const rawPub = new Uint8Array(await exportKey("raw-public", publicKey));
    assertEquals(rawPub.byteLength, pubLen);

    const rawSeed = new Uint8Array(await exportKey("raw-seed", privateKey));
    assertEquals(rawSeed.byteLength, 32);
  });

  Deno.test(`webcrypto ${name} import raw-seed round-trip`, async () => {
    const seed = new Uint8Array(32);
    crypto.getRandomValues(seed);

    const priv1 = await importKey(
      "raw-seed",
      seed,
      { name },
      true,
      ["sign"],
    );
    const priv2 = await importKey(
      "raw-seed",
      seed,
      { name },
      true,
      ["sign"],
    );

    // Both keys derived from the same seed must export the same seed.
    const seed1 = new Uint8Array(await exportKey("raw-seed", priv1));
    const seed2 = new Uint8Array(await exportKey("raw-seed", priv2));
    assertEquals(seed1, seed2);
    assertEquals(seed1, seed);
  });

  Deno.test(`webcrypto ${name} pkcs8/spki round-trip + sign/verify`, async () => {
    const orig = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    const pkcs8 = new Uint8Array(await exportKey("pkcs8", orig.privateKey));
    const spki = new Uint8Array(await exportKey("spki", orig.publicKey));

    const priv = await importKey("pkcs8", pkcs8, { name }, true, ["sign"]);
    const pub = await importKey("spki", spki, { name }, true, ["verify"]);

    const msg = new TextEncoder().encode("via der");
    const sig = await crypto.subtle.sign({ name } as AnyAlg, priv, msg);
    const ok = await crypto.subtle.verify({ name } as AnyAlg, pub, sig, msg);
    assert(ok);
  });

  Deno.test(`webcrypto ${name} jwk round-trip + sign/verify`, async () => {
    const orig = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    // deno-lint-ignore no-explicit-any
    const privJwk: any = await (crypto.subtle.exportKey as AnyAlg)(
      "jwk",
      orig.privateKey,
    );
    assertEquals(privJwk.kty, "AKP");
    assertEquals(privJwk.alg, name);
    assert(typeof privJwk.pub === "string");
    assert(typeof privJwk.priv === "string");
    assertEquals(privJwk.key_ops, ["sign"]);
    assertEquals(privJwk.ext, true);

    // deno-lint-ignore no-explicit-any
    const pubJwk: any = await (crypto.subtle.exportKey as AnyAlg)(
      "jwk",
      orig.publicKey,
    );
    assertEquals(pubJwk.kty, "AKP");
    assertEquals(pubJwk.alg, name);
    assert(typeof pubJwk.pub === "string");
    assertEquals(pubJwk.priv, undefined);
    assertEquals(pubJwk.key_ops, ["verify"]);
    // The public key embedded in the private JWK matches the public JWK.
    assertEquals(privJwk.pub, pubJwk.pub);

    const priv = await importKey("jwk", privJwk, { name }, true, ["sign"]);
    const pub = await importKey("jwk", pubJwk, { name }, true, ["verify"]);
    assertEquals(priv.type, "private");
    assertEquals(pub.type, "public");

    const msg = new TextEncoder().encode("via jwk");
    const sig = await crypto.subtle.sign({ name } as AnyAlg, priv, msg);
    assert(await crypto.subtle.verify({ name } as AnyAlg, pub, sig, msg));

    // Re-export the re-imported private key and confirm the seed survives.
    // deno-lint-ignore no-explicit-any
    const privJwk2: any = await (crypto.subtle.exportKey as AnyAlg)(
      "jwk",
      priv,
    );
    assertEquals(privJwk2.priv, privJwk.priv);
    assertEquals(privJwk2.pub, privJwk.pub);
  });

  Deno.test(`webcrypto ${name} jwk import rejects mismatched pub`, async () => {
    const orig = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    // deno-lint-ignore no-explicit-any
    const privJwk: any = await (crypto.subtle.exportKey as AnyAlg)(
      "jwk",
      orig.privateKey,
    );
    const other = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    // deno-lint-ignore no-explicit-any
    const otherJwk: any = await (crypto.subtle.exportKey as AnyAlg)(
      "jwk",
      other.publicKey,
    );
    privJwk.pub = otherJwk.pub;
    await assertRejects(
      async () => {
        await importKey("jwk", privJwk, { name }, true, ["sign"]);
      },
      DOMException,
    );
  });

  Deno.test(`webcrypto ${name} getPublicKey() returns matching public key`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;

    // getPublicKey lives on SubtleCrypto.prototype, not CryptoKey.prototype.
    assertEquals(typeof (privateKey as AnyKey).getPublicKey, "undefined");

    const derived = await (crypto.subtle as AnyKey).getPublicKey(
      privateKey,
      ["verify"],
    );
    assert(derived);
    assertEquals(derived.type, "public");
    assertEquals(derived.algorithm.name, name);
    assertEquals(derived.usages, ["verify"]);

    const rawPub = new Uint8Array(await exportKey("raw-public", publicKey));
    const rawDerived = new Uint8Array(await exportKey("raw-public", derived));
    assertEquals(rawDerived, rawPub);

    const data = new TextEncoder().encode("hi");
    const sig = await crypto.subtle.sign({ name } as AnyAlg, privateKey, data);
    assert(
      await crypto.subtle.verify({ name } as AnyAlg, derived, sig, data),
    );
  });

  Deno.test(`webcrypto ${name} getPublicKey() rejects invalid input`, async () => {
    const { publicKey, privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    // Public keys are not valid input.
    await assertRejects(
      () => (crypto.subtle as AnyKey).getPublicKey(publicKey, ["verify"]),
      DOMException,
    );
    // Invalid public-key usages for the algorithm reject with SyntaxError.
    await assertRejects(
      () => (crypto.subtle as AnyKey).getPublicKey(privateKey, ["sign"]),
      DOMException,
    );
  });

  Deno.test(`webcrypto ${name} signatures are non-deterministic`, async () => {
    const { privateKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    const data = new TextEncoder().encode("nondeterministic");
    const sig1 = new Uint8Array(
      await crypto.subtle.sign({ name } as AnyAlg, privateKey, data),
    );
    const sig2 = new Uint8Array(
      await crypto.subtle.sign({ name } as AnyAlg, privateKey, data),
    );
    // ML-DSA "hedged" signing uses fresh randomness, so two signatures of
    // the same message must (with overwhelming probability) differ.
    assertNotEquals(sig1, sig2);
  });
}

Deno.test("webcrypto ML-DSA rejects invalid key usages", async () => {
  await assertRejects(
    async () => {
      await crypto.subtle.generateKey(
        { name: "ML-DSA-44" } as AnyAlg,
        true,
        ["encrypt"],
      );
    },
    DOMException,
  );
});

Deno.test("webcrypto ML-DSA import raw-seed rejects wrong length", async () => {
  await assertRejects(
    async () => {
      await importKey(
        "raw-seed",
        new Uint8Array(31),
        { name: "ML-DSA-44" },
        true,
        ["sign"],
      );
    },
    DOMException,
  );
});

Deno.test("webcrypto ML-DSA import raw-public rejects wrong length", async () => {
  await assertRejects(
    async () => {
      await importKey(
        "raw-public",
        new Uint8Array(64),
        { name: "ML-DSA-65" },
        true,
        ["verify"],
      );
    },
    DOMException,
  );
});

Deno.test("webcrypto ML-DSA spki round-trips for all variants", async () => {
  for (const name of ["ML-DSA-44", "ML-DSA-65", "ML-DSA-87"]) {
    const { publicKey } = await crypto.subtle.generateKey(
      { name } as AnyAlg,
      true,
      ["sign", "verify"],
    ) as CryptoKeyPair;
    const spki = new Uint8Array(await exportKey("spki", publicKey));
    const re = await importKey("spki", spki, { name }, true, ["verify"]);
    assertEquals(re.algorithm.name, name);
  }
});

Deno.test("webcrypto ML-DSA jwk import rejects wrong kty", async () => {
  const { publicKey } = await crypto.subtle.generateKey(
    { name: "ML-DSA-65" } as AnyAlg,
    true,
    ["sign", "verify"],
  ) as CryptoKeyPair;
  // deno-lint-ignore no-explicit-any
  const jwk: any = await (crypto.subtle.exportKey as AnyAlg)("jwk", publicKey);
  jwk.kty = "OKP";
  await assertRejects(
    async () => {
      await importKey("jwk", jwk, { name: "ML-DSA-65" }, true, ["verify"]);
    },
    DOMException,
  );
});

Deno.test("webcrypto ML-DSA jwk import rejects mismatched alg", async () => {
  const { publicKey } = await crypto.subtle.generateKey(
    { name: "ML-DSA-65" } as AnyAlg,
    true,
    ["sign", "verify"],
  ) as CryptoKeyPair;
  // deno-lint-ignore no-explicit-any
  const jwk: any = await (crypto.subtle.exportKey as AnyAlg)("jwk", publicKey);
  jwk.alg = "ML-DSA-87";
  await assertRejects(
    async () => {
      await importKey("jwk", jwk, { name: "ML-DSA-65" }, true, ["verify"]);
    },
    DOMException,
  );
});

Deno.test("webcrypto ML-DSA jwk import rejects bad private usage", async () => {
  const orig = await crypto.subtle.generateKey(
    { name: "ML-DSA-65" } as AnyAlg,
    true,
    ["sign", "verify"],
  ) as CryptoKeyPair;
  // deno-lint-ignore no-explicit-any
  const jwk: any = await (crypto.subtle.exportKey as AnyAlg)(
    "jwk",
    orig.privateKey,
  );
  // A private (priv present) JWK may only be imported for "sign".
  await assertRejects(
    async () => {
      await importKey("jwk", jwk, { name: "ML-DSA-65" }, true, ["verify"]);
    },
    DOMException,
  );
});

// Signature made by OpenSSL 3.5 (an independent ML-DSA implementation) with:
//   openssl genpkey -algorithm ML-DSA-44 -pkeyopt hexseed:000102...1f
//   openssl pkeyutl -sign -rawin -pkeyopt context-string:ende-v1
// over the message "ende ml-dsa context vector".
const OPENSSL_ML_DSA_44_CONTEXT_SIG = [
  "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",
  "Sjh2Q9cc9k3DTuHoFRt6kLJZzkSA8+CJahI1nAHSqow7qISjKQ9zfNphzIA5CMbIt8lIJeJk",
  "jm6Z/I2eiDJdpy1Ann+nJT+/QHuk7gyBcxPnfSLxOym+imf4cPkAfikmCWaBR7YUVjKRAtCm",
  "T3PR5L1piSKXtk6B1CFkKgHddWBPRmFammv93siPBFrNQp73aA8SAeCKncgQUWpItCRrrm2q",
  "+IhkDl6Qw6PRDqrb57CH00S4UPB4TcZqOuVL7w2OXtj3uEU10Q8Hv4M3Z3OqjhkMIFd41teX",
  "18544SpjDcD4jokZE7ews85iYMz7nwEjQeye45pn6unln+TXzKiCMTpd4ryI1sOa/nX7PHzO",
  "Fw/aDu8wvVoa6DsMRoDVWkvkiEjfNhClSuIpBFhGuG3Kt6uU8KpS09KUtpZALBFCXYX2DV56",
  "a7c2X22OelO5wnWCJA/u/cQvbLmsBr/aPxD5Bt7GJMH2pnAQZqeM+Taj90Cq+7VJEeuY/i4B",
  "ycgfYGn9VmYTaibqD+Xs/ovJrtbvGnghNTcds91QoZ0QpxLZIik5FxLTT1cdXw1pVKyqbZjD",
  "o5Yw7DdhEVvxIy7AJajvRGUnJe1GgQjS0NS+u5btpAJuYBFjWXxzkkbQ1qEpTYh/cLkGKnaO",
  "7LdTPnt5td/lNtLV9hgNyTWF3+F1HrisAbKBm3lpAb8xKkfjT2aj6QK29NI0OK0NDDCS1jKW",
  "2/gtm0aP8ouApmzaTXWYY3guYBjoMABFJ25WGyiTytbf3GpI2G8UUWLg7ifkgyn34zlWvAUL",
  "w1ak9BpXxj9wLibs0C4EBgsTOkJKTFdnd4GOj6mzztriAwYQIS9Sen+GlZu4yt/g4fgaLkBF",
  "d4WHlZitr7G9wcXj/wQIEh8hIic6TVtcYHN9iMfJzNLe8AAAAAAAABMkNUo=",
].join("");

Deno.test("webcrypto ML-DSA-44 verifies an OpenSSL signature with context", async () => {
  const seed = Uint8Array.from({ length: 32 }, (_, i) => i);
  const privateKey = await importKey(
    "raw-seed",
    seed,
    { name: "ML-DSA-44" },
    true,
    ["sign"],
  );
  const publicKey = await (crypto.subtle as AnyKey).getPublicKey(
    privateKey,
    ["verify"],
  );
  const sig = Uint8Array.from(
    atob(OPENSSL_ML_DSA_44_CONTEXT_SIG),
    (c) => c.charCodeAt(0),
  );
  const data = new TextEncoder().encode("ende ml-dsa context vector");
  const context = new TextEncoder().encode("ende-v1");
  assert(
    await crypto.subtle.verify(
      { name: "ML-DSA-44", context } as AnyAlg,
      publicKey,
      sig,
      data,
    ),
  );
  assert(
    !await crypto.subtle.verify(
      { name: "ML-DSA-44" } as AnyAlg,
      publicKey,
      sig,
      data,
    ),
  );
});
