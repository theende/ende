if (import.meta.custom) {
  import.meta.custom.accept();
}

export function hello(): string {
  return "hello";
}
