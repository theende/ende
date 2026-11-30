// Where the origin data is: the data folder or the cache folder.
const exists = (path: string) => {
  try {
    Ende.statSync(path);
    return true;
  } catch {
    return false;
  }
};
console.log("in the data folder:", exists("data/ende/location_data"));
console.log("in the cache folder:", exists("cache/location_data"));
