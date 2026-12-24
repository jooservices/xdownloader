import { serve, type Scope } from "./feed.ts";

serve(globalThis as unknown as Scope);
