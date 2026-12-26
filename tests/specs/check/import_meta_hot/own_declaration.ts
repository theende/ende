declare global {
  interface ImportMeta {
    hot: { accept(): number };
  }
}

const result: number = import.meta.hot.accept();
console.log(result);
