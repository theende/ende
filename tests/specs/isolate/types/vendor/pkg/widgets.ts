export class Gadget {
  constructor(public label: string) {}

  static make(label: string): Gadget {
    return new Gadget(label);
  }

  shout(): string {
    return this.label.toUpperCase();
  }
}

export function makeGadget(label: string): Gadget {
  return new Gadget(label);
}

export let count = 0;
