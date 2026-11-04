// Framework-free wire forms used by HTTP helpers and the native stdin-only inventory CLI.
export function credentialVariants(value) {
  if (
    typeof value !== "string" ||
    !value ||
    Buffer.byteLength(value) > 64 * 1024 ||
    /[\r\n\0]/.test(value)
  )
    throw new Error("credential value limit");
  const json = JSON.stringify(value).slice(1, -1);
  const ascii = json.replace(
    /[\u007f-\uffff]/g,
    (ch) => "\\u" + ch.charCodeAt(0).toString(16).padStart(4, "0"),
  );
  return [
    ...new Set([
      value,
      encodeURIComponent(value),
      new URLSearchParams({ v: value }).toString().slice(2),
      json,
      ascii,
    ]),
  ];
}
