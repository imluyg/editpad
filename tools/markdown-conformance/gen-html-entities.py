import html.entities
def rust_str(s):
    out = '"'
    for ch in s:
        o = ord(ch)
        if ch == chr(92): out += chr(92) + chr(92)
        elif ch == '"': out += chr(92) + '"'
        elif 0x20 <= o < 0x7f: out += ch
        else: out += chr(92) + 'u{%x}' % o
    return out + '"'
items = sorted((k[:-1], v) for k, v in html.entities.html5.items() if k.endswith(';'))
print('//! HTML5 具名实体表（仅分号收尾形式），由 Python html.entities.html5 生成。')
print('//!')
print('//! 规范共 %d 条。按名字的字节序排列，供二分查找；生成脚本见' % len(items))
print('//! tools/markdown-conformance/gen-html-entities.py。不要手改表项。')
print()
print('/// 查 HTML5 具名实体；查不到返回 None。值可能是两个码位（如 ngE）。')
print("pub(super) fn named_entity(name: &str) -> Option<&'static str> {")
print('    NAMED.binary_search_by_key(&name, |&(key, _)| key).ok().map(|i| NAMED[i].1)')
print('}')
print()
print('const NAMED: &[(&str, &str)] = &[')
for k, v in items:
    print('    (%s, %s),' % (rust_str(k), rust_str(v)))
print('];')
