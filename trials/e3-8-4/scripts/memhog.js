// Memory hog: keeps allocating 1 MiB arrays. Must be stopped by the memory limit.
var keep = [];
while (true) { keep.push(new Array(65536).fill(keep.length + 0.5)); }
