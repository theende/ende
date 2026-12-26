console.log(import.meta.hot, "hot" in import.meta);
if (import.meta.hot) {
  import.meta.hot.accept();
}

const url = URL.createObjectURL(
  new Blob(["postMessage('hot' in import.meta); close();"], {
    type: "text/javascript",
  }),
);
new Worker(url, { type: "module" }).onmessage = ({ data }) => console.log(data);
