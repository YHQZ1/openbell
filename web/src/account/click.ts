const LETTERS = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
const FAIR = 256 - (256 % LETTERS.length);
export const CLICK_LENGTH = 14;

export function newClickId(
  random: (bytes: Uint8Array<ArrayBuffer>) => void = (bytes) => crypto.getRandomValues(bytes),
): string {
  let id = '';
  const bytes = new Uint8Array(CLICK_LENGTH);
  while (id.length < CLICK_LENGTH) {
    random(bytes);
    for (const byte of bytes) {
      if (byte < FAIR && id.length < CLICK_LENGTH) id += LETTERS.charAt(byte % LETTERS.length);
    }
  }
  return id;
}
