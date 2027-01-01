export type OptionalPermission =
  | "cookies"
  | "webRequest"
  | "proxy"
  | "clipboardRead"
  | "tabs"
  | "all-sites"
  | "inline-response";

export type BrowserKind = "chrome" | "edge" | "firefox";

export type PermissionState = { proxy: boolean; tabs?: boolean };

export type PermissionDetails =
  | { permissions: string[] }
  | { origins: string[] }
  | { permissions: string[]; origins: string[] };

export type PermissionApi = {
  request(details: PermissionDetails): Promise<boolean>;
};

export type PermissionsApi = PermissionApi & {
  contains(details: PermissionDetails): Promise<boolean>;
  remove(details: PermissionDetails): Promise<boolean>;
};

const GRANT_PERMISSIONS: readonly OptionalPermission[] = [
  "inline-response",
  "all-sites",
  "cookies",
  "clipboardRead",
  "tabs",
  "proxy",
];

function permissionDetails(permission: OptionalPermission, browser: BrowserKind): PermissionDetails {
  if (permission === "inline-response") {
    const permissions = browser === "firefox" ? ["webRequest", "webRequestBlocking"] : ["webRequest"];
    return { permissions, origins: ["<all_urls>"] };
  }
  if (permission === "all-sites") return { origins: ["<all_urls>"] };
  return { permissions: [permission] };
}

export function permissionState(api: { proxy?: unknown }): PermissionState {
  return { proxy: api.proxy !== undefined, tabs: false };
}

export async function loadPermissionState(
  api: { proxy?: unknown },
  permissions: Pick<PermissionsApi, "contains">,
): Promise<PermissionState> {
  const tabs = await hasPermission(permissions, "tabs");
  return { ...permissionState(api), tabs };
}

export function hasPermission(
  api: Pick<PermissionsApi, "contains">,
  permission: OptionalPermission,
  browser: BrowserKind = "chrome",
): Promise<boolean> {
  return api.contains(permissionDetails(permission, browser));
}

export function requestPermission(
  api: PermissionApi,
  permission: OptionalPermission,
  browser: BrowserKind = "chrome",
): Promise<boolean> {
  return api.request(permissionDetails(permission, browser));
}

export function removePermission(
  api: Pick<PermissionsApi, "remove">,
  permission: OptionalPermission,
  browser: BrowserKind = "chrome",
): Promise<boolean> {
  return api.remove(permissionDetails(permission, browser));
}

function renderTabsRow(granted: boolean): string {
  const status = granted ? "Đã cấp" : "Chưa cấp";
  const action = granted
    ? '<button type="button" data-permission-remove="tabs">Gỡ quyền</button>'
    : '<button type="button" data-permission="tabs">Cho phép khi cần</button>';
  return `<div data-permission-row="tabs"><strong>Danh sách tab</strong><p>Cho mục menu chuột phải "Tải link từ mọi tab" để đọc địa chỉ các tab đang mở.</p><span data-permission-state="tabs">${status}</span>${action}</div>`;
}

export function renderOptions(state: PermissionState): string {
  const proxyRow = state.proxy
    ? '<button type="button" data-permission="proxy">Đi theo proxy và VPN của trình duyệt</button>'
    : '<div role="status"><strong>Đi theo proxy</strong><span>Không khả dụng trong trình duyệt này</span></div>';
  return [
    "<main><h1>Tùy chọn extension</h1><p>Các lựa chọn khác nằm trong Cài đặt của app</p>",
    '<section aria-labelledby="permissions-title"><h2 id="permissions-title">Quyền, và vì sao cần</h2>',
    "<div><strong>Quản lý download</strong><p>downloads: chuyển download của trình duyệt sang app</p></div>",
    "<div><strong>Kết nối với app</strong><p>nativeMessaging và storage: trao đổi với app và giữ lựa chọn trên máy này</p></div>",
    "<div><strong>PDF, âm thanh, video và tải từ biểu mẫu</strong><p>Chrome và Edge hiện lời mời cho nội dung mở trong trình duyệt, rồi đưa tệp biểu mẫu vào app khi tải xong. Firefox gửi biểu mẫu POST cho app trước khi trình duyệt gửi.</p><button type=\"button\" data-permission=\"inline-response\">Bật lời mời tải bằng app</button></div>",
    "<div><strong>Đọc các trang web</strong><p>Để tìm link và video. Không gửi nội dung trang đi đâu.</p><button type=\"button\" data-permission=\"all-sites\">Cho phép khi cần</button></div>",
    "<div><strong>Cookie</strong><p>Để tải file sau đăng nhập. Chỉ gửi cho app trên máy của bạn.</p><button type=\"button\" data-permission=\"cookies\">Cho phép khi cần</button></div>",
    "<div><strong>Clipboard</strong><p>Chỉ đọc khi bạn chọn dán link.</p><button type=\"button\" data-permission=\"clipboardRead\">Cho phép khi cần</button></div>",
    renderTabsRow(state.tabs === true),
    "<div><strong>Cửa sổ ẩn danh</strong><p>Bật quyền này trong phần cài đặt extension của trình duyệt.</p></div>",
    `</section><section aria-labelledby="connection-title"><h2 id="connection-title">Kết nối</h2>${proxyRow}</section></main>`,
  ].join("");
}

function bindGrantButtons(
  root: HTMLElement,
  permissions: PermissionApi,
  browser: BrowserKind,
  onTabsGranted: () => void,
): void {
  for (const permission of GRANT_PERMISSIONS) {
    const button = root.querySelector<HTMLButtonElement>(`[data-permission="${permission}"]`);
    button?.addEventListener("click", async () => {
      const granted = await requestPermission(permissions, permission, browser);
      if (permission === "tabs" && granted) onTabsGranted();
    });
  }
}

function bindRemoveTabsButton(
  root: HTMLElement,
  permissions: Pick<PermissionsApi, "remove">,
  browser: BrowserKind,
  onTabsRemoved: () => void,
): void {
  const button = root.querySelector<HTMLButtonElement>('[data-permission-remove="tabs"]');
  button?.addEventListener("click", async () => {
    if (await removePermission(permissions, "tabs", browser)) onTabsRemoved();
  });
}

export async function mountOptions(
  root: HTMLElement,
  api: { proxy?: unknown },
  permissions: PermissionsApi,
  browser: BrowserKind = "chrome",
): Promise<void> {
  let state = await loadPermissionState(api, permissions);
  const draw = (): void => {
    root.innerHTML = renderOptions(state);
    bindGrantButtons(root, permissions, browser, () => {
      state = { ...state, tabs: true };
      draw();
    });
    bindRemoveTabsButton(root, permissions, browser, () => {
      state = { ...state, tabs: false };
      draw();
    });
  };
  draw();
}
