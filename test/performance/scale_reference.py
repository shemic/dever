"""与 scale.py 同一函数图的独立 Rust/Go 对端；不链接 Dever 运行库。"""

import argparse
import json
import os
from pathlib import Path
import resource
import shutil

from scale import execute, fingerprint


def source(count, shape, language, changed=False, signature=False):
    definitions = []
    expected = []
    if shape == "owned":
        # 与正式 Dever 输入一致：每段最多 100 层，所有段都依赖 step0。
        depth = 100
        definitions.append("struct Parcel { title: String, tags: Vec<String>, number: i64 }" if language == "rust"
                           else "type Parcel struct { title string; tags []string; number int64 }")
        for index in range(count - 1):
            extra = (", extra: i64" if language == "rust" else ", extra int64") if signature and index == 0 else ""
            if index == 0:
                increment = "extra" if signature else str(2 if changed else 1)
                terms = ["value.title.chars().count() as i64", "value.tags.len() as i64", "value.number", increment] if language == "rust" else ["int64(len([]rune(value.title)))", "int64(len(value.tags))", "value.number", increment]
            else:
                callee = index - 1 if index % depth else 0
                call = "value, 1" if signature and callee == 0 else "value"
                terms = [f"step{callee}({call})", "1"]
            body = sum_terms(terms, language)
            definitions.append(f"fn step{index}(value: &Parcel{extra}) -> i64 {{ {body} }}" if language == "rust"
                               else f"func step{index}(value Parcel{extra}) int64 {{ return {body} }}")
        heads = [min(start + depth, count - 1) - 1 for start in range(0, count - 1, depth)]
        value = "&parcel" if language == "rust" else "parcel"
        terms = [f"step{head}({value}{', 1' if signature and head == 0 else ''})" for head in heads]
        body = sum_terms(terms, language)
        definitions.append(
            'fn answer() -> i64 {\nlet parcel = Parcel { title: "hello".into(), tags: vec!["one".into(), "two".into()], number: 3 };\n' + body + '\n}'
            if language == "rust" else
            'func answer() int64 {\nparcel := Parcel{title: "hello", tags: []string{"one", "two"}, number: 3}\nreturn ' + body + '\n}')
        bottom = 11 + int(changed and not signature)
        result = sum(bottom + head % depth + int(head >= depth) for head in heads)
        return entry(definitions, language), result
    if shape == "handler":
        extra = (", offset: i64" if language == "rust" else ", offset int64") if signature else ""
        result = sum_terms(["transform(value)", "offset"], language) if signature else "transform(value)"
        definitions.append(f"fn apply<F: Fn(i64) -> i64>(value: i64, transform: F{extra}) -> i64 {{ {result} }}" if language == "rust" else f"func apply(value int64, transform func(int64) int64{extra}) int64 {{ return {result} }}")
        for index in range(count - 2):
            increment = str(2 if changed and index == 0 else 1)
            definitions.append(function(f"step{index}", ["value"], [sum_terms(["value", increment], language)], language))
        terms = [f"apply(1, step{index}" + (", 0)" if signature else ")") for index in range(count - 2)]
        definitions.append(function("answer", [], ["0", *terms], language))
        result = 2 * (count - 2) + int(changed and count > 2)
        return entry(definitions, language), result
    for index in range(count - 1):
        inputs = ["value"] + (["extra"] if signature and index == 0 else [])
        increment = "extra" if signature and index == 0 else str(2 if changed and index == 0 else 1)
        terms = ["value", increment]
        if shape == "tree":
            terms.extend(f"step{child}(value)" for child in [2 * index + 1, 2 * index + 2] if child < count - 1)
        elif index > 0:
            parent = index - 1 if shape in ("chain", "linear") else (index - 1) // 2
            arguments = "value, 1" if signature and parent == 0 else "value"
            terms = [f"step{parent}({arguments})", "1"]
        if shape != "tree":
            expected.append((expected[parent] + 1) if index else (2 + int(changed)))
        definitions.append(function(f"step{index}", inputs, [sum_terms(terms, language)], language))
    indices = [0] if shape == "tree" else [count - 2] if shape == "linear" else range(count - 1)
    terms = [f"step{index}({'1, 1' if signature and index == 0 else '1'})" for index in indices]
    definitions.append(function("answer", [], terms, language))
    result = 2 * (count - 1) + int(changed) if shape == "tree" else expected[-1] if shape == "linear" else sum(expected)
    return entry(definitions, language), result


def entry(definitions, language):
    if language == "rust":
        definitions.append('fn main() { println!("{}", answer()); }')
    else:
        definitions.insert(0, 'package main\nimport "fmt"\n\n// Dever Int 溢出终止当前调用；Go 的默认回绕不满足这个合同。\nfunc add(a, b int64) int64 {\n  result := a + b\n  if (b > 0 && result < a) || (b < 0 && result > a) { panic("integer overflow") }\n  return result\n}')
        definitions.append('func main() { fmt.Println(answer()) }')
    return '\n\n'.join(definitions) + '\n'


def sum_terms(terms, language):
    if language == "rust":
        return " + ".join(terms)
    value = terms[0]
    for term in terms[1:]:
        value = f"add({value}, {term})"
    return value


def function(name, inputs, terms, language):
    if language == "rust":
        parameters = ", ".join(f"{value}: i64" for value in inputs)
        body = terms[0] if len(terms) == 1 else 'let mut answer = 0i64;\n' + '\n'.join(f'answer += {term};' for term in terms) + '\nanswer'
        return f"fn {name}({parameters}) -> i64 {{\n{body}\n}}"
    parameters = ", ".join(f"{value} int64" for value in inputs)
    body = "return " + terms[0] if len(terms) == 1 else 'answer := int64(0)\n' + '\n'.join(f'answer = add(answer, {term})' for term in terms) + '\nreturn answer'
    return f"func {name}({parameters}) int64 {{\n{body}\n}}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--language', choices=['rust', 'go'], required=True)
    parser.add_argument('--profile', choices=['dev', 'release'], default='release')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--sizes', nargs='+', type=int, default=[100, 1000, 10000])
    parser.add_argument('--shapes', nargs='+', choices=['tree', 'linear', 'layered', 'chain', 'handler', 'owned'], default=['tree', 'linear'])
    args = parser.parse_args()
    if args.language == 'go' and args.profile != 'release':
        parser.error('Go uses its normal optimized build; no equivalent Cargo dev profile')
    if any(size < 2 for size in args.sizes):
        parser.error('sizes must include at least one function and answer')
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    (root / "scale_reference.py").write_bytes(Path(__file__).read_bytes())
    (root / "scale.py").write_bytes(Path(__file__).with_name("scale.py").read_bytes())
    resource.setrlimit(resource.RLIMIT_AS, (6 * 1024 ** 3, 6 * 1024 ** 3))
    # 使用已复现深调用图需要的 rustc 官方线程栈配置，沿用新旧对照的资源总上限。
    os.environ['RUST_MIN_STACK'] = '16777216'
    os.environ['GOMAXPROCS'] = '1'
    version = execute(['rustc', '+1.95.0', '--version', '--verbose'] if args.language == 'rust' else ['go', 'version'], root, 'toolchain', 30)
    if version['exit_code']:
        raise SystemExit('reference toolchain is unavailable: ' + version['stderr'])
    cgroup = Path('/sys/fs/cgroup')
    report = dict(language=args.language, profile=args.profile, driver_sha256=fingerprint(root / "scale_reference.py"), rounds=3, timeout_seconds=900,
                  toolchain=Path(version['stdout']).read_text(), semantics='signed 64-bit checked addition; same graph and results; standalone native compiler',
                  environment=dict(cpu_max=(cgroup/'cpu.max').read_text().strip(), memory_max=(cgroup/'memory.max').read_text().strip(),
                                   cpu_affinity=sorted(os.sched_getaffinity(0)), virtual_address_limit_bytes=6 * 1024 ** 3,
                                   build_jobs=1, go_max_procs=1, application_cache='separate case identity; dependencies remain shared'), samples=[])
    initial = dict(line.split() for line in (cgroup/'memory.events').read_text().splitlines())['oom_kill']
    for size in args.sizes:
        for shape in args.shapes:
            stop = False
            for repeat in range(3):
                case = root/f'{shape}-{size}-{repeat}'
                case.mkdir()
                path = case/('main.rs' if args.language == 'rust' else 'main.go')
                if args.language == 'rust':
                    path.write_text(source(size, shape, args.language)[0])
                    (case/'Cargo.toml').write_text('[package]\nname = "scale-reference"\nversion = "0.0.1"\nedition = "2024"\n[workspace]\n[[bin]]\nname = "reference"\npath = "main.rs"\n[profile.dev]\ndebug = 0\nincremental = true\noverflow-checks = true\n[profile.release]\nlto = "fat"\ncodegen-units = 1\noverflow-checks = true\nstrip = "symbols"\n')
                    prepared = execute(['cargo', '+1.95.0', 'generate-lockfile', '--manifest-path', str(case/'Cargo.toml'), '--offline'], case, 'lock', 30)
                    if prepared['exit_code']: raise SystemExit('reference lock preparation failed: ' + prepared['stderr'])
                else:
                    # 每轮是新的应用身份，避免不同目录中的 main.go 共享 command-line-arguments 缓存。
                    # 标准库仍复用已有缓存；同一轮的无改动/改体/改签名继续使用本轮身份。
                    (case/'go.mod').write_text(f'module scale-reference/{root.name}/{case.name}\n\ngo 1.25.0\n')
                for scenario, changed, signature in [('first', False, False), ('unchanged', False, False), ('body', True, False), ('signature', False, True)]:
                    text, expected = source(size, shape, args.language, changed, signature)
                    if scenario != 'unchanged':
                        path.write_text(text)
                    binary = case/scenario
                    command = ['cargo', '+1.95.0', 'build', '--manifest-path', str(case/'Cargo.toml'), '--target-dir', str(case/'target'), '--profile', args.profile, '--locked', '--offline', '-j', '1'] if args.language == 'rust' else ['go', '-C', str(case), 'build', '-buildvcs=false', '-p', '1', '-trimpath', '-x', '-o', str(binary), '.']
                    sample = dict(size=size, shape=shape, repeat=repeat, scenario=scenario,
                                  source_sha256=fingerprint(path), source_bytes=path.stat().st_size, source_lines=len(text.splitlines()), expected=expected,
                                  **execute(command, case, scenario, 900))
                    sample['correct'] = False
                    if sample['exit_code'] == 0:
                        if args.language == 'rust':
                            directory = 'release' if args.profile == 'release' else 'debug'
                            shutil.copyfile(case/'target'/directory/'reference', binary)
                            binary.chmod(0o755)
                        ran = execute([str(binary)], case, scenario+'-run', 900)
                        sample.update(execution=ran, correct=ran['exit_code']==0 and Path(ran['stdout']).read_text().strip()==str(expected),
                                      binary_sha256=fingerprint(binary), binary_bytes=binary.stat().st_size)
                    report['samples'].append(sample)
                    (root/'results.json').write_text(json.dumps(report, indent=2)+'\n')
                    print(json.dumps(sample), flush=True)
                    if dict(line.split() for line in (cgroup/'memory.events').read_text().splitlines())['oom_kill'] != initial:
                        raise SystemExit('remaining work not executed after cgroup OOM')
                    if not sample['correct']:
                        stop = True
                        break
                if stop:
                    break
    raise SystemExit(0 if all(sample['correct'] for sample in report['samples']) else 1)


if __name__ == '__main__':
    main()
