// A package whose rule is sync: the app's calls into it return values.
export function shout(text: string): string {
  return text.toUpperCase();
}

export async function later(text: string): Promise<string> {
  return await Promise.resolve(text);
}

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

// Its own type error isn't the app's.
export const broken: number = "not a number";
