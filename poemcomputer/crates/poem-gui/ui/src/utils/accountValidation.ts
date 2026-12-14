/** Match the server's email and new-password rules; existing login passwords are unchanged. */
export function validAccountEmail(value: string): boolean {
  const email = value.trim().toLowerCase();
  return email.length <= 128 && /^[a-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?\.[a-z]{2,63}$/.test(email);
}

export function validNewPassword(value: string): boolean {
  return value.length >= 8 && value.length <= 64 && /[a-z]/i.test(value) && /\d/.test(value) && !/\s/.test(value);
}
