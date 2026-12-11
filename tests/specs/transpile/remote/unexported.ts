// Foo is declared in a module the package doesn't export, so no jsr:
// specifier reaches it.
import { foo } from "jsr:@endetest/type-only-import@1.0.0";

export const value = foo;
