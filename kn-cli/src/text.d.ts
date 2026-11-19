// Markdown compiled into the binary as text (`import … with { type: 'text' }`, kn-dev spec p5/22 C4).
declare module '*.md' {
  const text: string;
  export default text;
}
