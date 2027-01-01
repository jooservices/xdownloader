// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { RemoteEntry } from "../data/index.ts";
import { forgetSettings } from "../data/engine-settings.ts";
import { store } from "../data/store.ts";
import { sampleResponse } from "./sample-data.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({
  getClient: () => ({ start: () => () => undefined, retry: () => undefined }),
  subscribe: () => () => undefined,
}));

type Logged = { method: string; path: string; query: string; headers: Headers; body: unknown };
type Override = (request: Request) => Response | undefined | Promise<Response | undefined>;
let requests: Logged[];
let override: Override | undefined;

const json = (value: unknown, status = 200): Response => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const problem = (status: number, code: string, values: Record<string, string> = {}): Response =>
  new Response(JSON.stringify({ type: "x", status, code, values, request_id: "r" }), { status, headers: { "content-type": "application/problem+json" } });
const download = json({ id: "dl_new", revision: 1, name: "x", state: "queued" }, 201);
const operation = (): Response => json({ id: "op_1", state: "running", total: 0, results: [], undo_until: null }, 202);
const file = (path: string): RemoteEntry => ({ name: path.split("/").at(-1) ?? "", path, folder: false, size: 10, modified_at: "2026-11-18T12:00:00Z" });
const folder = (path: string): RemoteEntry => ({ ...file(path), folder: true, size: null });
const page = (items: RemoteEntry[], next: string | null = null): Response => json({ items, next });
const calls = (method: string, path: string): Logged[] => requests.filter((call) => call.method === method && call.path === path);
const at = (path: string) => (request: Request): boolean => new URL(request.url).pathname === path;

beforeEach(() => {
  requests = [];
  override = undefined;
  forgetSettings();
  store.setConnection("open");
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = request.method === "GET" || request.method === "DELETE" ? "" : await request.clone().text();
    requests.push({ method: request.method, path: url.pathname, query: url.search, headers: request.headers, body: text === "" ? undefined : JSON.parse(text) });
    return (await override?.(request)) ?? sampleResponse(request);
  });
});

afterEach(() => {
  cleanup();
  store.setConnection("open");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function open(): void {
  const router = createMemoryRouter(routes, { initialEntries: ["/browse"] });
  render(<Providers><RouterProvider router={router} /></Providers>);
}

async function ready(): Promise<void> {
  await screen.findByRole("heading", { level: 1, name: "Duyệt kho file" });
  await screen.findByRole("row", { name: /almalinux/ });
}

const rowTexts = (): string[] => screen.getAllByRole("row").map((row) => row.textContent ?? "");

test("AC1 the sample data shows the tabs, the path and the files in the order of the design", async () => {
  open();
  await ready();
  expect(screen.getByText("FTP, SFTP, WebDAV và S3, xem như thư mục trên máy")).toBeTruthy();
  expect(screen.getByRole("heading", { level: 2, name: "Kết nối" })).toBeTruthy();
  const tabs = ["ftp.vnu.edu.vn", "nas-cong-ty", "ban-dung", "nextcloud"].map((name) => screen.getByRole("button", { name }));
  expect(tabs.map((tab) => tab.getAttribute("aria-pressed"))).toEqual(["true", "false", "false", "false"]);
  expect(screen.getByRole("heading", { level: 2, name: "ftp://ftp.vnu.edu.vn" })).toBeTruthy();
  expect(within(screen.getByRole("navigation", { name: "Đường dẫn" })).getAllByRole("listitem").map((item) => item.textContent)).toEqual(["pub", "linux"]);
  expect(screen.getByRole("button", { name: "Thêm kết nối" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }).textContent).toBe("Sửa");
  expect(screen.getByRole("button", { name: "Tải cả thư mục" })).toBeTruthy();
  expect(rowTexts()).toEqual(["TênDung lượngSửa lúcThao tác", "iso20/12", "tools02/11", "almalinux-9.6.iso10,2 GB18/11Tải", "README.txt4 KB18/11Tải"]);
  expect(screen.getAllByRole("button", { name: /^Tải: / }).map((button) => button.getAttribute("aria-label"))).toEqual(["Tải: almalinux-9.6.iso", "Tải: README.txt"]);
});

test("AC1 without connections the view says so and keeps the button to add one", async () => {
  override = (request) => (at("/api/v1/remotes")(request) ? json([]) : undefined);
  open();
  expect(await screen.findByText("Chưa có kết nối")).toBeTruthy();
  expect(screen.getByText("Thêm máy chủ FTP, NAS hoặc kho S3 để duyệt.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Thêm kết nối" })).toBeTruthy();
});

test("AC1 while the connections are read there are grey bars and no buttons", async () => {
  override = (request) => (at("/api/v1/remotes")(request) ? new Promise<Response>(() => undefined) : undefined);
  open();
  expect(await screen.findByRole("status", { name: "Đang đọc danh sách" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Thêm kết nối" })).toBeNull();
});

test("a connection list that cannot be read offers to try again", async () => {
  override = (request) => (at("/api/v1/remotes")(request) ? problem(503, "engine.unreachable") : undefined);
  open();
  expect(await screen.findByText("Không đọc được danh sách. Mã lỗi: engine.unreachable")).toBeTruthy();
  override = undefined;
  await userEvent.click(screen.getByRole("button", { name: "Thử lại" }));
  await ready();
});

test("a folder opens with a click, and the crumbs walk back", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Mở thư mục iso" }));
  await screen.findByRole("row", { name: /a\.iso/ });
  expect(calls("GET", "/api/v1/remotes/rm_vnu/entries").map((call) => call.query)).toEqual(["?path=pub%2Flinux", "?path=pub%2Flinux%2Fiso"]);
  expect(within(screen.getByRole("navigation", { name: "Đường dẫn" })).getAllByRole("listitem").map((item) => item.textContent)).toEqual(["pub", "linux", "iso"]);
  expect(screen.getByText("iso", { selector: "[aria-current]" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "pub" }));
  expect(await screen.findByText("Thư mục trống")).toBeTruthy();
  expect(screen.getByText("Không có file nào trong thư mục này.")).toBeTruthy();
});

test("a tab opens its own remote, and choosing the same tab again goes back to its first folder", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  expect(await screen.findByRole("heading", { level: 2, name: "sftp://nas-cong-ty" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "nas-cong-ty" }).getAttribute("aria-pressed")).toBe("true");
  await user.click(screen.getByRole("button", { name: "ftp.vnu.edu.vn" }));
  await ready();
  await user.click(screen.getByRole("button", { name: "Mở thư mục iso" }));
  await screen.findByRole("row", { name: /a\.iso/ });
  await user.click(screen.getByRole("button", { name: "ftp.vnu.edu.vn" }));
  await ready();
});

test("a listing is read page by page with the cursor", async () => {
  const user = userEvent.setup();
  override = (request) => {
    if (!at("/api/v1/remotes/rm_vnu/entries")(request)) return undefined;
    return new URL(request.url).searchParams.get("cursor") === "c2" ? page([file("pub/linux/b.iso")]) : page([file("pub/linux/a.iso")], "c2");
  };
  open();
  await screen.findByRole("row", { name: /a\.iso/ });
  await user.click(screen.getByRole("button", { name: "Xem thêm" }));
  await screen.findByRole("row", { name: /b\.iso/ });
  expect(calls("GET", "/api/v1/remotes/rm_vnu/entries").map((call) => call.query)).toEqual(["?path=pub%2Flinux", "?path=pub%2Flinux&cursor=c2"]);
  expect(screen.queryByRole("button", { name: "Xem thêm" })).toBeNull();
});

test.each([
  [403, "remote.denied", {}, "Máy từ xa này chưa được phép"],
  [502, "source.unreachable", {}, "Không tới được máy chủ"],
  [401, "source.sign_in", {}, "Máy chủ yêu cầu đăng nhập"],
  [409, "sftp.host_key", { fingerprint: "SHA256:abc", kind: "ed25519", previous: "SHA256:old" }, "SHA256:abc"],
])("a folder answered with %i %s shows the sentence of the catalogue and can be read again", async (status, code, values, words) => {
  const user = userEvent.setup();
  override = (request) => (at("/api/v1/remotes/rm_vnu/entries")(request) ? problem(status, code, values) : undefined);
  open();
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain(words);
  expect(screen.queryByRole("button", { name: "Tải cả thư mục" })?.hasAttribute("disabled")).toBe(false);
  override = undefined;
  await user.click(within(alert).getByRole("button", { name: "Thử lại" }));
  await ready();
});

test("Download sends the full address, with the id of the credential and never a password", async () => {
  const user = userEvent.setup();
  override = (request) => {
    if (at("/api/v1/remotes")(request)) return json([{ id: "rm_a", name: "a", protocol: "sftp", host: "user:pw@nas.local", port: 22, user: "an", path: "/data", credential: "cr_a", bucket: null, region: null }]);
    if (at("/api/v1/remotes/rm_a/entries")(request)) return page([file("/data/sub dir/ảnh.jpg")]);
    return at("/api/v1/downloads")(request) ? download : undefined;
  };
  open();
  await user.click(await screen.findByRole("button", { name: "Tải: ảnh.jpg" }));
  expect(await screen.findByText("Đã thêm: ảnh.jpg")).toBeTruthy();
  const sent = calls("POST", "/api/v1/downloads");
  expect(sent.length).toBe(1);
  expect(sent[0]?.body).toEqual({ url: "sftp://nas.local:22/data/sub%20dir/%E1%BA%A3nh.jpg", credential: "cr_a" });
  expect(sent[0]?.headers.get("Idempotency-Key")).toBeTruthy();
  expect(JSON.stringify(requests.map((call) => [call.path, call.query, call.body]))).not.toContain("pw");
});

test("Download of a file without a credential sends only the address, and a refusal is shown with its sentence", async () => {
  const user = userEvent.setup();
  override = (request) => (at("/api/v1/downloads")(request) ? problem(422, "link.invalid") : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tải: README.txt" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Link không hợp lệ");
  expect(calls("POST", "/api/v1/downloads")[0]?.body).toEqual({ url: "ftp://ftp.vnu.edu.vn:21/pub/linux/README.txt" });
});

test("AC2 the folder linux is downloaded as linux/iso/a.iso: the path below the chosen folder is kept", async () => {
  const user = userEvent.setup();
  override = (request) => (at("/api/v1/operations")(request) ? operation() : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  expect(await screen.findByText("Đã thêm cả thư mục: 3 file")).toBeTruthy();
  const sent = calls("POST", "/api/v1/operations");
  expect(sent.length).toBe(1);
  const body = sent[0]?.body as { action: string; links: { url: string; target: { root: string; folder: string; name: string } }[] };
  expect(body.action).toBe("add");
  expect(body.links.map((link) => [link.url, link.target.folder, link.target.name]).sort()).toEqual([
    ["ftp://ftp.vnu.edu.vn:21/pub/linux/README.txt", "linux", "README.txt"],
    ["ftp://ftp.vnu.edu.vn:21/pub/linux/almalinux-9.6.iso", "linux", "almalinux-9.6.iso"],
    ["ftp://ftp.vnu.edu.vn:21/pub/linux/iso/a.iso", "linux/iso", "a.iso"],
  ]);
  expect(new Set(body.links.map((link) => link.target.root))).toEqual(new Set(["root-sample"]));
});

test("a folder without files, and a folder that cannot be read, are told", async () => {
  const user = userEvent.setup();
  override = (request) => (at("/api/v1/remotes/rm_vnu/entries")(request) ? page([]) : undefined);
  open();
  await screen.findByText("Thư mục trống");
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  expect(await screen.findByText("Thư mục này không có file nào để tải.")).toBeTruthy();
  override = (request) => {
    if (!at("/api/v1/remotes/rm_vnu/entries")(request)) return undefined;
    return new URL(request.url).searchParams.get("cursor") === null ? page([folder("pub/linux/iso")], null) : undefined;
  };
  cleanup();
  open();
  await screen.findByRole("row", { name: /iso/ });
  override = (request) => (at("/api/v1/remotes/rm_vnu/entries")(request) ? problem(502, "source.unreachable") : undefined);
  await userEvent.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Không tới được máy chủ");
  expect(calls("POST", "/api/v1/operations")).toEqual([]);
});

test("a failed add operation is shown with its sentence", async () => {
  const user = userEvent.setup();
  override = (request) => (at("/api/v1/operations")(request) ? problem(422, "operation.invalid") : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
});

// 10 subfolders of count / 10 files each: no listing is long, as a real server pages its answers.
function tree(count: number): Override {
  return (request) => {
    if (at("/api/v1/operations")(request)) return operation();
    if (!at("/api/v1/remotes/rm_vnu/entries")(request)) return undefined;
    const where = new URL(request.url).searchParams.get("path") ?? "";
    if (where === "pub/linux") return page(Array.from({ length: 10 }, (_, at) => folder(`pub/linux/d${at}`)));
    return page(Array.from({ length: count / 10 }, (_, at) => file(`${where}/f${at}.bin`)));
  };
}

test("more than 5,000 files: the user is asked first, and Cancel adds nothing", async () => {
  const user = userEvent.setup();
  override = tree(5010);
  open();
  await screen.findByRole("row", { name: /d0/ });
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  const ask = await screen.findByRole("dialog", { name: "Thư mục có rất nhiều file" }, { timeout: 20000 });
  expect(ask.textContent).toContain("Thư mục này có 5010 file");
  await user.click(within(ask).getByRole("button", { name: "Hủy" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(calls("POST", "/api/v1/operations")).toEqual([]);
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Thư mục có rất nhiều file" }, { timeout: 20000 })).getByRole("button", { name: "Thêm 5010 file" }));
  expect(await screen.findByText("Đã thêm cả thư mục: 5010 file")).toBeTruthy();
  expect(((calls("POST", "/api/v1/operations")[0]?.body as { links: unknown[] }).links).length).toBe(5010);
});

test("exactly 5,000 files are added without asking", async () => {
  const user = userEvent.setup();
  override = tree(5000);
  open();
  await screen.findByRole("row", { name: /d0/ });
  await user.click(screen.getByRole("button", { name: "Tải cả thư mục" }));
  expect(await screen.findByText("Đã thêm cả thư mục: 5000 file", {}, { timeout: 20000 })).toBeTruthy();
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("Add connection sends the password to /credentials only, and the remote holds the id", async () => {
  const user = userEvent.setup();
  const logs = [vi.spyOn(console, "log"), vi.spyOn(console, "warn"), vi.spyOn(console, "error"), vi.spyOn(console, "info"), vi.spyOn(console, "debug")];
  override = (request) => {
    if (request.method === "POST" && at("/api/v1/credentials")(request)) return json({ id: "cr_new", site: "h", user: "u", method: "auto" }, 201);
    if (request.method === "POST" && at("/api/v1/remotes")(request)) return json({}, 201);
    return undefined;
  };
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  expect(within(dialog).getByRole("combobox", { name: "Loại" }).getAttribute("data-autofocus")).not.toBeNull();
  expect(within(dialog).queryByLabelText("Bucket")).toBeNull();
  const save = within(dialog).getByRole("button", { name: "Kết nối" });
  expect(save.hasAttribute("disabled")).toBe(true);
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "files.example.com");
  await user.type(within(dialog).getByLabelText("Tên đăng nhập"), "an");
  await user.type(within(dialog).getByLabelText("Mật khẩu hoặc khóa"), "hunter2-secret");
  await user.type(within(dialog).getByLabelText("Thư mục bắt đầu"), "pub");
  expect((within(dialog).getByLabelText("Mật khẩu hoặc khóa") as HTMLInputElement).type).toBe("password");
  await user.click(save);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(calls("POST", "/api/v1/credentials")[0]?.body).toEqual({ site: "files.example.com", user: "an", password: "hunter2-secret", method: "auto" });
  expect(calls("POST", "/api/v1/remotes")[0]?.body).toEqual({ name: "files.example.com", protocol: "ftp", host: "files.example.com", port: 21, user: "an", path: "pub", credential: "cr_new", bucket: null, region: null });
  const everything = JSON.stringify(requests.filter((call) => call.path !== "/api/v1/credentials").map((call) => [call.path, call.query, call.body]));
  expect(everything).not.toContain("hunter2");
  expect(document.body.innerHTML).not.toContain("hunter2");
  logs.forEach((log) => expect(JSON.stringify(log.mock.calls)).not.toContain("hunter2"));
  expect(calls("GET", "/api/v1/remotes").length).toBe(2);
});

test("a protocol sets its port, S3 asks for a bucket and a region, and a name is kept", async () => {
  const user = userEvent.setup();
  override = (request) => (request.method === "POST" && at("/api/v1/remotes")(request) ? json({}, 201) : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  await user.click(within(dialog).getByRole("combobox", { name: "Loại" }));
  const options = await screen.findAllByRole("option", { hidden: true });
  await user.click(options.find((option) => option.textContent === "S3") as HTMLElement);
  expect((within(dialog).getByLabelText("Cổng") as HTMLInputElement).value).toBe("443");
  await user.type(within(dialog).getByLabelText("Tên"), "kho");
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "s3.example.com");
  await user.type(within(dialog).getByLabelText("Bucket"), "ban-dung");
  await user.type(within(dialog).getByLabelText("Vùng"), "ap-1");
  await user.click(within(dialog).getByRole("button", { name: "Kết nối" }));
  await waitFor(() => expect(calls("POST", "/api/v1/remotes").length).toBe(1));
  expect(calls("POST", "/api/v1/remotes")[0]?.body).toMatchObject({ name: "kho", protocol: "s3", port: 443, bucket: "ban-dung", region: "ap-1", credential: null });
  expect(calls("POST", "/api/v1/credentials")).toEqual([]);
});

test("a port that is emptied disables Connect", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "h");
  expect(within(dialog).getByRole("button", { name: "Kết nối" }).hasAttribute("disabled")).toBe(false);
  await user.clear(within(dialog).getByLabelText("Cổng"));
  expect(within(dialog).getByRole("button", { name: "Kết nối" }).hasAttribute("disabled")).toBe(true);
});

test("a refused connection shows the sentence with the field, and Cancel closes the dialog", async () => {
  const user = userEvent.setup();
  override = (request) => (request.method === "POST" && at("/api/v1/remotes")(request) ? problem(422, "remote.invalid", { field: "host" }) : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "bad host");
  await user.click(within(dialog).getByRole("button", { name: "Kết nối" }));
  expect((await within(dialog).findByRole("alert")).textContent).toContain("host");
  await user.click(within(dialog).getByRole("button", { name: "Hủy" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a password the engine refuses stops the save and shows why", async () => {
  const user = userEvent.setup();
  override = (request) => (request.method === "POST" && at("/api/v1/credentials")(request) ? problem(422, "credential.invalid") : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "h");
  await user.type(within(dialog).getByLabelText("Mật khẩu hoặc khóa"), "x");
  await user.click(within(dialog).getByRole("button", { name: "Kết nối" }));
  expect(await within(dialog).findByRole("alert")).toBeTruthy();
  expect(calls("POST", "/api/v1/remotes")).toEqual([]);
});

test("Edit sends PATCH with the fields of the form, keeps the credential, and a new password makes a new credential", async () => {
  const user = userEvent.setup();
  override = (request) => {
    if (request.method === "PATCH") return json({});
    if (request.method === "POST" && at("/api/v1/credentials")(request)) return json({ id: "cr_2", site: "h", user: "u", method: "auto" }, 201);
    return undefined;
  };
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }));
  let dialog = await screen.findByRole("dialog", { name: "Sửa kết nối" });
  expect((within(dialog).getByLabelText("Địa chỉ") as HTMLInputElement).value).toBe("ftp.vnu.edu.vn");
  await user.clear(within(dialog).getByLabelText("Tên"));
  await user.type(within(dialog).getByLabelText("Tên"), "vnu");
  await user.click(within(dialog).getByRole("button", { name: "Kết nối" }));
  await waitFor(() => expect(calls("PATCH", "/api/v1/remotes/rm_vnu").length).toBe(1));
  expect(calls("PATCH", "/api/v1/remotes/rm_vnu")[0]?.body).toEqual({ name: "vnu", protocol: "ftp", host: "ftp.vnu.edu.vn", port: 21, user: "anonymous", path: "pub/linux", credential: null, bucket: null, region: null });
  await user.click(await screen.findByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }));
  dialog = await screen.findByRole("dialog", { name: "Sửa kết nối" });
  await user.type(within(dialog).getByLabelText("Mật khẩu hoặc khóa"), "new-secret");
  await user.click(within(dialog).getByRole("button", { name: "Kết nối" }));
  await waitFor(() => expect(calls("PATCH", "/api/v1/remotes/rm_vnu").length).toBe(2));
  expect(calls("PATCH", "/api/v1/remotes/rm_vnu")[1]?.body).toMatchObject({ credential: "cr_2" });
  expect(JSON.stringify(calls("PATCH", "/api/v1/remotes/rm_vnu"))).not.toContain("new-secret");
});

test("a remote with a credential says that an empty password keeps it", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  await user.click(await screen.findByRole("button", { name: "Sửa: nas-cong-ty" }));
  const dialog = await screen.findByRole("dialog", { name: "Sửa kết nối" });
  expect(within(dialog).getByText("Để trống để giữ mật khẩu đang dùng")).toBeTruthy();
});

test("Delete is inside the edit dialog, removes the remote and reads the list again", async () => {
  const user = userEvent.setup();
  override = (request) => (request.method === "DELETE" ? new Response(null, { status: 204 }) : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }));
  const dialog = await screen.findByRole("dialog", { name: "Sửa kết nối" });
  expect(within(dialog).getByText("Các file đã tải về vẫn còn nguyên.")).toBeTruthy();
  await user.click(within(dialog).getByRole("button", { name: "Xóa kết nối" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(calls("DELETE", "/api/v1/remotes/rm_vnu").length).toBe(1);
  expect(calls("GET", "/api/v1/remotes").length).toBe(2);
});

test("a remote that is already gone is told when it is deleted", async () => {
  const user = userEvent.setup();
  override = (request) => (request.method === "DELETE" ? problem(404, "remote.missing") : undefined);
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }));
  const dialog = await screen.findByRole("dialog", { name: "Sửa kết nối" });
  await user.click(within(dialog).getByRole("button", { name: "Xóa kết nối" }));
  expect((await within(dialog).findByRole("alert")).textContent).toContain("Không tìm thấy máy từ xa");
});

test("AC3 when the engine stops the view says so, actions are disabled and typed text stays", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Thêm kết nối" }));
  const dialog = await screen.findByRole("dialog", { name: "Thêm kết nối" });
  await user.type(within(dialog).getByLabelText("Địa chỉ"), "files.example.com");
  await user.type(within(dialog).getByLabelText("Mật khẩu hoặc khóa"), "typed-secret");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối tới máy đang tải")).toBeTruthy();
  expect(screen.getByText("Phần đang nhập được giữ lại. Trang này tự nối lại sau 5 giây.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Thêm kết nối" })).toBeNull();
  expect(within(dialog).getByRole("button", { name: "Kết nối" }).hasAttribute("disabled")).toBe(true);
  expect((within(dialog).getByLabelText("Địa chỉ") as HTMLInputElement).value).toBe("files.example.com");
  expect((within(dialog).getByLabelText("Địa chỉ") as HTMLInputElement).disabled).toBe(true);
  expect((within(dialog).getByLabelText("Mật khẩu hoặc khóa") as HTMLInputElement).value).toBe("typed-secret");
  expect(within(screen.getByRole("region", { name: "Duyệt kho file" })).getByRole("button", { name: "Nối lại ngay" })).toBeTruthy();
  const offline = document.querySelector("[hidden]");
  expect(offline?.querySelectorAll("button:not([disabled])").length).toBeGreaterThan(0);
  act(() => store.setConnection("open"));
  await waitFor(() => expect(screen.queryByText("Mất kết nối tới máy đang tải")).toBeNull());
  expect((within(dialog).getByLabelText("Địa chỉ") as HTMLInputElement).value).toBe("files.example.com");
  expect((within(dialog).getByLabelText("Địa chỉ") as HTMLInputElement).disabled).toBe(false);
});

test("while offline the file buttons are disabled in the listing that stays behind", async () => {
  open();
  await ready();
  act(() => store.setConnection("offline"));
  await screen.findByText("Mất kết nối tới máy đang tải");
  const hidden = document.querySelector("[hidden]") as HTMLElement;
  expect(Array.from(hidden.querySelectorAll("button")).filter((button) => /^(Tải|Mở thư mục)/.test(button.getAttribute("aria-label") ?? button.textContent ?? "")).every((button) => button.disabled)).toBe(true);
});

test("AC4 Tab reaches every control in reading order, and Enter opens a folder", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const names: string[] = [];
  screen.getByRole("region", { name: "Duyệt kho file" }).focus();
  for (let step = 0; step < 10; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    names.push(now.getAttribute("aria-label") ?? now.textContent ?? "");
  }
  expect(names).toEqual([
    "Thêm kết nối", "ftp.vnu.edu.vn", "nas-cong-ty", "ban-dung", "nextcloud", "Sửa: ftp.vnu.edu.vn", "Tải cả thư mục",
    "pub", "File trong thư mục", "Mở thư mục iso",
  ]);
  await user.keyboard("{Enter}");
  await screen.findByRole("row", { name: /a\.iso/ });
});

test("AC4 axe (WCAG 2.2 AA) reports 0 faults on the listing, the dialogs, the empty, loading and offline states", async () => {
  const user = userEvent.setup();
  const audit = async (): Promise<void> => {
    const result = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] }, rules: { "color-contrast": { enabled: false } } });
    expect(result.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" | ")}`)).toEqual([]);
  };
  open();
  await ready();
  await audit();
  await user.click(screen.getByRole("button", { name: "Sửa: ftp.vnu.edu.vn" }));
  await screen.findByRole("dialog", { name: "Sửa kết nối" });
  await audit();
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  act(() => store.setConnection("engine_stopped"));
  await screen.findByText("Mất kết nối tới máy đang tải");
  await audit();
  cleanup();
  store.setConnection("open");
  override = (request) => (at("/api/v1/remotes")(request) ? json([]) : undefined);
  open();
  await screen.findByText("Chưa có kết nối");
  await audit();
  cleanup();
  override = (request) => (at("/api/v1/remotes")(request) ? new Promise<Response>(() => undefined) : undefined);
  open();
  await screen.findByRole("status", { name: "Đang đọc danh sách" });
  await audit();
  cleanup();
  override = (request) => (at("/api/v1/remotes/rm_vnu/entries")(request) ? problem(409, "sftp.host_key", { fingerprint: "SHA256:x", kind: "ed25519", previous: "SHA256:y" }) : undefined);
  open();
  await screen.findByRole("alert");
  await audit();
  await user.click(screen.getByRole("button", { name: "Tin cậy khóa mới" }));
  await screen.findByRole("dialog", { name: "Tin cậy khóa máy chủ?" });
  await audit();
});

test("XDWL-557 AC1: changed SFTP host key shows old and new fingerprints with a warning, never trusts automatically, and Cancel stays refused", async () => {
  const user = userEvent.setup();
  override = (request) =>
    at("/api/v1/remotes/rm_nas/entries")(request)
      ? problem(409, "sftp.host_key", { fingerprint: "SHA256:newkey", kind: "ed25519", previous: "SHA256:oldkey" })
      : undefined;
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("Khóa của máy chủ đã đổi");
  expect(alert.textContent).toContain("SHA256:oldkey");
  expect(alert.textContent).toContain("SHA256:newkey");
  expect(calls("POST", "/api/v1/remotes/rm_nas/host-keys")).toEqual([]);

  await user.click(within(alert).getByRole("button", { name: "Tin cậy khóa mới" }));
  const dialog = await screen.findByRole("dialog", { name: "Tin cậy khóa máy chủ?" });
  expect(dialog.textContent).toContain("sftp://nas-cong-ty");
  expect(dialog.textContent).toContain("ed25519");
  expect(dialog.textContent).toContain("SHA256:oldkey");
  expect(dialog.textContent).toContain("SHA256:newkey");
  expect(within(dialog).getByRole("button", { name: "Hủy" }).getAttribute("data-autofocus")).not.toBeNull();
  expect(within(dialog).getByRole("button", { name: "Tin cậy" }).getAttribute("data-autofocus")).toBeNull();

  await user.click(within(dialog).getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(calls("POST", "/api/v1/remotes/rm_nas/host-keys")).toEqual([]);
  expect((await screen.findByRole("alert")).textContent).toContain("SHA256:newkey");
});

test("XDWL-557 AC2: clicking Trust sends POST /remotes/{id}/host-keys with replace true and retries the listing", async () => {
  const user = userEvent.setup();
  let trusted = false;
  override = (request) => {
    if (request.method === "POST" && at("/api/v1/remotes/rm_nas/host-keys")(request)) {
      trusted = true;
      return new Response(null, { status: 204 });
    }
    if (at("/api/v1/remotes/rm_nas/entries")(request)) {
      return trusted
        ? page([file("backup.tar.gz")])
        : problem(409, "sftp.host_key", { fingerprint: "SHA256:newkey", kind: "ed25519", previous: "SHA256:oldkey" });
    }
    return undefined;
  };
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  const alert = await screen.findByRole("alert");
  expect(calls("POST", "/api/v1/remotes/rm_nas/host-keys")).toEqual([]);

  await user.click(within(alert).getByRole("button", { name: "Tin cậy khóa mới" }));
  const dialog = await screen.findByRole("dialog", { name: "Tin cậy khóa máy chủ?" });
  await user.click(within(dialog).getByRole("button", { name: "Tin cậy" }));

  await screen.findByRole("row", { name: /backup\.tar\.gz/ });
  expect(screen.queryByRole("dialog")).toBeNull();
  const posts = calls("POST", "/api/v1/remotes/rm_nas/host-keys");
  expect(posts).toHaveLength(1);
  expect(posts[0]?.body).toEqual({ fingerprint: "SHA256:newkey", replace: true });
  expect(calls("GET", "/api/v1/remotes/rm_nas/entries")).toHaveLength(2);
});

test("a first-time SFTP host key omits replace and shows the unknown-key warning without placeholders", async () => {
  const user = userEvent.setup();
  let trusted = false;
  override = (request) => {
    if (request.method === "POST" && at("/api/v1/remotes/rm_nas/host-keys")(request)) {
      trusted = true;
      return new Response(null, { status: 204 });
    }
    if (at("/api/v1/remotes/rm_nas/entries")(request)) {
      return trusted
        ? page([file("first.bin")])
        : problem(409, "sftp.host_key", { fingerprint: "SHA256:firstkey" });
    }
    return undefined;
  };
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("SHA256:firstkey");
  expect(alert.textContent).not.toContain("{previous}");

  await user.click(within(alert).getByRole("button", { name: "Tin cậy khóa mới" }));
  const dialog = await screen.findByRole("dialog", { name: "Tin cậy khóa máy chủ?" });
  expect(dialog.textContent).toContain("SHA256:firstkey");
  expect(dialog.textContent).not.toContain("Dấu vân tay đã lưu");
  expect(dialog.textContent).not.toContain("Loại khóa");

  await user.click(within(dialog).getByRole("button", { name: "Tin cậy" }));
  await screen.findByRole("row", { name: /first\.bin/ });
  expect(calls("POST", "/api/v1/remotes/rm_nas/host-keys")[0]?.body).toEqual({ fingerprint: "SHA256:firstkey" });
});

test("a failed host-key trust shows the error in the dialog without retrying, and offline disables Trust", async () => {
  const user = userEvent.setup();
  let attempt = 0;
  override = (request) => {
    if (request.method === "POST" && at("/api/v1/remotes/rm_nas/host-keys")(request)) {
      attempt += 1;
      return attempt === 1
        ? problem(403, "access.denied")
        : problem(409, "sftp.host_key", { fingerprint: "SHA256:newer", kind: "ed25519", previous: "SHA256:oldkey" });
    }
    if (at("/api/v1/remotes/rm_nas/entries")(request)) {
      return problem(409, "sftp.host_key", { fingerprint: "SHA256:newkey", kind: "ed25519", previous: "SHA256:oldkey" });
    }
    return undefined;
  };
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "nas-cong-ty" }));
  await user.click(within(await screen.findByRole("alert")).getByRole("button", { name: "Tin cậy khóa mới" }));
  const dialog = await screen.findByRole("dialog", { name: "Tin cậy khóa máy chủ?" });
  await user.click(within(dialog).getByRole("button", { name: "Tin cậy" }));

  expect(await within(dialog).findByRole("alert")).toBeTruthy();
  expect(calls("GET", "/api/v1/remotes/rm_nas/entries")).toHaveLength(1);

  await user.click(within(dialog).getByRole("button", { name: "Tin cậy" }));
  await waitFor(() => expect((within(dialog).getByRole("alert").textContent ?? "")).toContain("SHA256:newer"));
  expect(calls("GET", "/api/v1/remotes/rm_nas/entries")).toHaveLength(1);

  act(() => store.setConnection("offline"));
  expect(within(dialog).getByRole("button", { name: "Tin cậy" }).hasAttribute("disabled")).toBe(true);
  expect(within(dialog).getByRole("button", { name: "Hủy" }).hasAttribute("disabled")).toBe(false);
});
