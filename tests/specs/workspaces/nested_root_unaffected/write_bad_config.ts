// Writes an ancestor config that doesn't parse. (Kept out of the fixtures,
// which the formatter checks.)
Ende.writeTextFileSync("c/ende.json", "{ not json\n");
