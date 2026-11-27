use super::*;
use dever::compiler::check::ownership;

fn decisions(text: &str) -> (Program, Vec<Ownership>) {
    let program = check(text).unwrap();
    let decisions = ownership::analyze(&program);
    (program, decisions)
}

#[test]
fn disjoint_fields_move_without_cloning_the_record_or_other_fields() {
    let (_, decisions) = decisions(
        "type Pair { left: Text, right: Text }\nswap(value: Pair) (out: Pair) { out = Pair { left = value.right, right = value.left } }\nshared(value: Pair) (out: Pair, original: Pair) { out = Pair { left = value.right, right = value.left }\noriginal = value }\nsame(value: Pair) (out: Pair) { out = Pair { left = value.left, right = value.left } }",
    );
    assert!(
        !decisions[0]
            .reads
            .values()
            .any(|access| *access == Access::Clone)
    );
    assert_eq!(decisions[0].parameters, vec![Storage::Owned]);
    assert_eq!(
        decisions[1]
            .reads
            .values()
            .filter(|access| **access == Access::Clone)
            .count(),
        2
    );
    assert_eq!(
        decisions[2]
            .reads
            .values()
            .filter(|access| **access == Access::Clone)
            .count(),
        1
    );
}

#[test]
fn read_only_parameters_and_aliases_borrow_without_clones() {
    let (_, decisions) = decisions(
        "size(value: Text) (n: Int) { alias = value\nn = length(alias) }\nf(value: Text) (n: Int) { n = size(value) }",
    );
    for decision in &decisions {
        assert_eq!(decision.parameters, vec![Storage::Borrowed]);
        assert!(
            !decision
                .reads
                .values()
                .any(|access| matches!(access, Access::Clone | Access::Move))
        );
    }
    assert_eq!(decisions[0].locals[1], Storage::Borrowed);
}

#[test]
fn outputs_move_at_last_use_and_copy_only_when_the_original_is_still_needed() {
    let (_, decisions) = decisions(
        "identity(value: Text) (out: Text) { out = value }\nf(value: Text) (first: Text, second: Text) { first = identity(value)\nsecond = value }",
    );
    assert_eq!(decisions[0].parameters, vec![Storage::Owned]);
    assert_eq!(decisions[1].parameters, vec![Storage::Owned]);
    assert_eq!(
        decisions[1]
            .reads
            .values()
            .filter(|access| **access == Access::Clone)
            .count(),
        1
    );
    assert_eq!(
        decisions[0]
            .reads
            .values()
            .filter(|access| **access == Access::Clone)
            .count(),
        0
    );
}

#[test]
fn disjoint_rule_branches_do_not_force_copies_between_each_other() {
    let (_, decisions) = decisions(
        "rule choose(flag: Bool, value: Text) (out: Text)\n| flag | value | out |\n| true | - | value |\n| false | - | value |\n",
    );
    assert_eq!(
        decisions[0].parameters,
        vec![Storage::Owned, Storage::Owned]
    );
    assert_eq!(
        decisions[0]
            .reads
            .values()
            .filter(|access| **access == Access::Move)
            .count(),
        2
    );
    assert!(
        !decisions[0]
            .reads
            .values()
            .any(|access| *access == Access::Clone)
    );
}

#[test]
fn scalar_field_reads_borrow_records_and_field_writes_move_after_computing_the_value() {
    let (_, decisions) = decisions(
        "type Item { name: Text, count: Int }\ncount(item: Item) (n: Int) { n = item.count }\nincrement(item: Item) (out: Item) { out = item\nout.count = out.count + 1 }",
    );
    assert_eq!(decisions[0].parameters, vec![Storage::Borrowed]);
    assert_eq!(decisions[1].parameters, vec![Storage::Owned]);
    assert!(
        !decisions[1]
            .reads
            .values()
            .any(|access| *access == Access::Clone)
    );
}

#[test]
fn choice_payloads_move_together_but_clone_when_the_whole_value_is_returned() {
    let (_, decisions) = decisions(
        "type Pair { Both(first: Text, second: Text) }\nrule split(pair: Pair) (first: Text, second: Text)\n| pair | first | second |\n| Both(a, b) | a | b |\nrule keep(pair: Pair) (first: Text, whole: Pair)\n| pair | first | whole |\n| Both(a, b) | a | pair |\n",
    );
    assert_eq!(decisions[0].parameters, vec![Storage::Owned]);
    assert!(
        decisions[0]
            .projections
            .values()
            .all(|access| *access == Access::Move)
    );
    assert_eq!(
        decisions[1]
            .projections
            .values()
            .filter(|access| **access == Access::Clone)
            .count(),
        1
    );
}

#[test]
fn nonnull_check_borrows_or_moves_according_to_the_successful_use() {
    let (_, decisions) = decisions(
        "size(value: Text?) (n: Int) { check value != null else Invalid\nn = length(value) }\nread(value: Text?) (out: Text) { check value != null else Invalid\nout = value }",
    );
    assert_eq!(decisions[0].parameters, vec![Storage::Borrowed]);
    assert_eq!(decisions[1].parameters, vec![Storage::Owned]);
    assert_eq!(
        decisions[0]
            .projections
            .values()
            .copied()
            .collect::<Vec<_>>(),
        vec![Access::Borrow]
    );
    assert_eq!(
        decisions[1]
            .projections
            .values()
            .copied()
            .collect::<Vec<_>>(),
        vec![Access::Move]
    );
}

#[test]
fn fresh_results_are_owned_locally_even_when_only_borrowed_later() {
    let (_, decisions) = decisions(
        "make() (value: Text?) { value = \"name\" }\nf() (n: Int) { value = make()\ncheck value != null else Invalid\nn = length(value) }",
    );
    assert_eq!(decisions[1].locals[0], Storage::Owned);
    assert!(
        !decisions[1]
            .reads
            .values()
            .any(|access| *access == Access::Clone)
    );
}

#[test]
fn borrowed_aliases_keep_owners_alive_only_until_the_last_read() {
    let (_, decisions) = decisions(
        "after(value: Text) (out: Text, n: Int) { alias = value\nout = value\nn = length(alias) }\nbefore(value: Text) (out: Text, n: Int) { alias = value\nn = length(alias)\nout = value }",
    );
    assert_eq!(
        decisions[0]
            .reads
            .values()
            .filter(|a| **a == Access::Clone)
            .count(),
        1
    );
    assert!(decisions[1].reads.values().all(|a| *a != Access::Clone));
}

#[test]
fn collection_lookup_borrows_until_the_last_element_use() {
    let (_, decisions) = decisions(
        "size(values: List<Text>, index: Int) (n: Int) { value = get(values, index)\ncheck value != null else NotFound\nn = length(value) }\nafter(values: List<Text>) (out: List<Text>, n: Int) { value = get(values, 0)\ncheck value != null else NotFound\nout = append(values, \"tail\")\nn = length(value) }\nbefore(values: List<Text>) (out: List<Text>, n: Int) { value = get(values, 0)\ncheck value != null else NotFound\nn = length(value)\nout = append(values, \"tail\") }",
    );
    assert_eq!(decisions[0].parameters[0], Storage::Borrowed);
    assert_eq!(decisions[0].locals[2], Storage::Borrowed);
    assert!(decisions[0].reads.values().all(|a| *a != Access::Clone));
    assert_eq!(
        decisions[1]
            .reads
            .values()
            .filter(|a| **a == Access::Clone)
            .count(),
        1
    );
    assert!(decisions[2].reads.values().all(|a| *a != Access::Clone));
}
