export const ACCOUNT_CHANGED_EVENT = 'poem-account-changed';

/** 登录/注册/保存资料/退出/令牌失效后派发,侧栏账号气泡监听并重新读取。 */
export function notifyAccountChanged(): void {
  window.dispatchEvent(new CustomEvent(ACCOUNT_CHANGED_EVENT));
}
