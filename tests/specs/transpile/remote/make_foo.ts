import { Foo } from "jsr:@endetest/subset-type-graph@0.1.0";
import { Foo as SelfTyped } from "jsr:@endetest/self-types@1.0.0";

export function makeFoo() {
  return new Foo();
}

export function makeSelfTyped() {
  return new SelfTyped();
}
