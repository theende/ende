import.meta.hot.accept();
import.meta.hot?.accept(1);
import.meta.hot?.accept((mod) => mod.count);
import.meta.hot?.on("vite:beforePrune", (event) => event.updates);
import.meta.hot!.data = {};
