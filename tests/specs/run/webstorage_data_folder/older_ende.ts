// What an older Ende writes: origin data in the cache folder.
Ende.mkdirSync("cache/location_data/abc", { recursive: true });
Ende.writeTextFileSync("cache/location_data/abc/local_storage", "older");
