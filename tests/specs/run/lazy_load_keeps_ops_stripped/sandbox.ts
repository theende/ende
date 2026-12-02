import { opsAddedByLazyLoad } from "./vendor/sandboxed/mod.ts";
import { report } from "./ops_added_by_lazy_load.ts";

report("sandbox", await opsAddedByLazyLoad());
