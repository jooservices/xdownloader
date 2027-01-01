import { expect, test } from "vitest";
import type { Remote, RemoteEntry } from "../data/index.ts";
import { MANY_FILES, PORTS, crumbs, fileLink, folderLinks, formOf, formReady, hostKeyBody, hostKeyOf, remoteBody, remoteTitle, remoteUrl, shortDate, targetFolder } from "../views/source/browse-model.ts";

const remote = (extra: Partial<Remote> = {}): Remote => ({ id: "rm", name: "n", protocol: "ftp", host: "ftp.vnu.edu.vn", port: 21, user: "an", path: "pub", credential: null, bucket: null, region: null, ...extra });
const entry = (path: string): RemoteEntry => ({ name: path.split("/").at(-1) ?? "", path, folder: false, size: 1, modified_at: null });

test("the limit to ask at is 5,000 files", () => {
  expect(MANY_FILES).toBe(5000);
});

test("crumbs walk down a path and keep a leading slash", () => {
  expect(crumbs("pub/linux")).toEqual([{ name: "pub", path: "pub" }, { name: "linux", path: "pub/linux" }]);
  expect(crumbs("/pub//linux/")).toEqual([{ name: "pub", path: "/pub" }, { name: "linux", path: "/pub/linux" }]);
  expect(crumbs("")).toEqual([]);
});

test("the address is built from protocol, host, port and path, with no user and no password", () => {
  expect(remoteUrl(remote(), "pub/linux/a b.iso")).toBe("ftp://ftp.vnu.edu.vn:21/pub/linux/a%20b.iso");
  expect(remoteUrl(remote({ protocol: "ftps", port: 990 }), "/x")).toBe("ftps://ftp.vnu.edu.vn:990/x");
  expect(remoteUrl(remote({ protocol: "sftp", port: 22 }), "x")).toBe("sftp://ftp.vnu.edu.vn:22/x");
  expect(remoteUrl(remote({ protocol: "webdav", port: 80 }), "x")).toBe("webdav://ftp.vnu.edu.vn:80/x");
  expect(remoteUrl(remote({ protocol: "webdav", port: 443 }), "x")).toBe("webdavs://ftp.vnu.edu.vn:443/x");
  expect(remoteUrl(remote({ protocol: "s3", bucket: "ban-dung" }), "a/b")).toBe("s3://ban-dung/a/b");
  expect(remoteUrl(remote({ protocol: "s3", bucket: null, host: "kho" }), "a")).toBe("s3://kho/a");
  expect(remoteUrl(remote({ host: "an:hunter2@nas.local" }), "x")).toBe("ftp://nas.local:21/x");
  expect(remoteUrl(remote({ host: "::1" }), "x")).toBe("ftp://[::1]:21/x");
  expect(remoteUrl(remote({ host: "[::1]" }), "x")).toBe("ftp://[::1]:21/x");
  expect(remoteUrl(remote({ host: "ftp.vnu.edu.vn" }), "")).toBe("ftp://ftp.vnu.edu.vn:21/");
});

test("the title is protocol://host", () => {
  expect(remoteTitle(remote())).toBe("ftp://ftp.vnu.edu.vn");
});

test("the target folder keeps the path below the chosen folder, with the folder itself", () => {
  expect(targetFolder("pub/linux", "pub/linux/iso/a.iso")).toBe("linux/iso");
  expect(targetFolder("pub/linux", "pub/linux/README")).toBe("linux");
  expect(targetFolder("/pub/linux/", "/pub/linux/iso/deep/a.iso")).toBe("linux/iso/deep");
  expect(targetFolder("linux", "linux/a")).toBe("linux");
  expect(targetFolder("", "a/b.iso")).toBe("a");
  expect(targetFolder("", "b.iso")).toBe("");
});

test("a link holds the credential by its id only when the remote has one", () => {
  expect(fileLink(remote(), entry("pub/a"))).toEqual({ url: "ftp://ftp.vnu.edu.vn:21/pub/a" });
  expect(fileLink(remote({ credential: "cr_1" }), entry("pub/a"))).toEqual({ url: "ftp://ftp.vnu.edu.vn:21/pub/a", credential: "cr_1" });
});

test("folder links put every file under the chosen folder of the chosen root", () => {
  expect(folderLinks(remote(), "pub/linux", [entry("pub/linux/iso/a.iso")], "root_1")).toEqual([
    { url: "ftp://ftp.vnu.edu.vn:21/pub/linux/iso/a.iso", target: { root: "root_1", folder: "linux/iso", name: "a.iso" } },
  ]);
});

test("the form of a new connection is FTP on port 21, and the form of a remote is its fields", () => {
  expect(formOf(undefined)).toEqual({ protocol: "ftp", name: "", host: "", port: PORTS.ftp, user: "", path: "", bucket: "", region: "", password: "" });
  expect(formOf(remote({ protocol: "s3", bucket: "b", region: "r" }))).toMatchObject({ protocol: "s3", bucket: "b", region: "r", password: "" });
  expect(formOf(remote())).toMatchObject({ bucket: "", region: "" });
});

test("the body has the id of the credential, never the password, and the host names a nameless connection", () => {
  const form = { ...formOf(undefined), host: " h ", user: " u ", path: " p ", password: "secret" };
  const body = remoteBody(form, "cr_1");
  expect(body).toEqual({ name: "h", protocol: "ftp", host: "h", port: 21, user: "u", path: "p", credential: "cr_1", bucket: null, region: null });
  expect(JSON.stringify(body)).not.toContain("secret");
  expect(remoteBody({ ...form, name: " kho ", protocol: "s3", bucket: " b ", region: " r " }, null)).toMatchObject({ name: "kho", bucket: "b", region: "r", credential: null });
  expect(remoteBody({ ...form, protocol: "s3" }, null)).toMatchObject({ bucket: null, region: null });
  expect(remoteBody({ ...form, bucket: "b", region: "r" }, null)).toMatchObject({ bucket: null, region: null });
});

test("a connection needs a host and a port", () => {
  expect(formReady({ ...formOf(undefined), host: "h" })).toBe(true);
  expect(formReady({ ...formOf(undefined), host: " " })).toBe(false);
  expect(formReady({ ...formOf(undefined), host: "h", port: 0 })).toBe(false);
});

test("a date is day and month with a slash, and a missing date is empty", () => {
  expect(shortDate("2026-12-20T12:00:00Z", "vi")).toBe("20/12");
  expect(shortDate("2026-11-02T12:00:00Z", "en")).toBe("02/11");
  expect(shortDate(null, "vi")).toBe("");
});

test("hostKeyOf extracts trustable SFTP host-key values and rejects other or empty refusals", () => {
  expect(hostKeyOf({ code: "sftp.host_key", values: { fingerprint: " SHA256:new ", kind: " ed25519 ", previous: " SHA256:old " } })).toEqual({
    fingerprint: "SHA256:new",
    kind: "ed25519",
    previous: "SHA256:old",
  });
  expect(hostKeyOf({ code: "sftp.host_key", values: { fingerprint: "SHA256:first" } })).toEqual({
    fingerprint: "SHA256:first",
    kind: "",
    previous: "",
  });
  expect(hostKeyOf({ code: "sftp.host_key", values: { fingerprint: "  ", kind: "ed25519", previous: "SHA256:old" } })).toBeUndefined();
  expect(hostKeyOf({ code: "sftp.host_key", values: {} })).toBeUndefined();
  expect(hostKeyOf({ code: "remote.denied", values: { fingerprint: "SHA256:new" } })).toBeUndefined();
});

test("hostKeyBody sets replace true only when a previous fingerprint is being replaced", () => {
  expect(hostKeyBody({ fingerprint: "SHA256:new", kind: "ed25519", previous: "SHA256:old" })).toEqual({
    fingerprint: "SHA256:new",
    replace: true,
  });
  expect(hostKeyBody({ fingerprint: "SHA256:first", kind: "ed25519", previous: "" })).toEqual({
    fingerprint: "SHA256:first",
  });
});
