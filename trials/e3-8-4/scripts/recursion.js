// Unbounded recursion: must be stopped by the stack limit with an exception, not a crash.
function f(n) { return f(n + 1) + 1; }
f(0);
