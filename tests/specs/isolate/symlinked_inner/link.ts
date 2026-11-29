// vendor/a/b is a link to real_b, and vendor/x/m a link to ../y/m.
Ende.symlinkSync("../../real_b", "vendor/a/b");
Ende.symlinkSync("../y/m", "vendor/x/m");
