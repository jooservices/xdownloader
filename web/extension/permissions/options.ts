export type OptionalPermission = "cookies" | "webRequest" | "proxy" | "clipboardRead" | "all-sites" | "inline-response";

export type PermissionState = { proxy: boolean };

export type PermissionApi = {
  request(details: { permissions: string[] } | { origins: string[] } | { permissions: string[]; origins: string[] }): Promise<boolean>;
};

export function permissionState(api: { proxy?: unknown }): PermissionState {
  return { proxy: api.proxy !== undefined };
}

export function requestPermission(
  api: PermissionApi,
  permission: OptionalPermission,
  browser: "chrome" | "edge" | "firefox" = "chrome",
): Promise<boolean> {
  if (permission === "inline-response") {
    const permissions = browser === "firefox" ? ["webRequest", "webRequestBlocking"] : ["webRequest"];
    return api.request({ permissions, origins: ["<all_urls>"] });
  }
  if (permission === "all-sites") return api.request({ origins: ["<all_urls>"] });
  return api.request({ permissions: [permission] });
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
    "<div><strong>Cửa sổ ẩn danh</strong><p>Bật quyền này trong phần cài đặt extension của trình duyệt.</p></div>",
    `</section><section aria-labelledby="connection-title"><h2 id="connection-title">Kết nối</h2>${proxyRow}</section></main>`,
  ].join("");
}
