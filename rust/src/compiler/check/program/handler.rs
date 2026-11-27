//! handler 输入接收合同内的所有值，输出保证不得弱于声明；不依赖实现的检查顺序。

use super::*;

pub(super) fn check(
    index: usize,
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
) -> Result<(), Diagnostic> {
    for binding in &calls.contracts[index] {
        let contract = binding
            .parameter
            .kind
            .handler
            .as_ref()
            .expect("handler parameter");
        let target = &calls.functions[binding.target];
        let expected_inputs = types.inputs(&contract.inputs)?;
        let expected_outputs = types.fields(&contract.outputs)?;
        let actual_inputs = types.inputs(&target.inputs)?;
        let actual_outputs = types.fields(&target.outputs)?;
        let compatible = expected_inputs.len() == actual_inputs.len()
            && expected_outputs.len() == actual_outputs.len()
            && expected_inputs
                .iter()
                .zip(&actual_inputs)
                .all(|(expected, actual)| accepts(actual, expected))
            && expected_outputs
                .iter()
                .zip(&actual_outputs)
                .all(|(expected, actual)| {
                    expected.name == actual.name && accepts(expected, actual)
                });
        if !compatible {
            let mut error = Diagnostic::new(
                "C005",
                "handler input, named output or numeric range does not satisfy its declaration",
                binding.span,
            );
            error
                .related
                .push((binding.parameter.span, "handler contract".into()));
            error.related.push((target.span, "bound function".into()));
            return Err(error);
        }
    }
    Ok(())
}

fn accepts(receiver: &Field, value: &Field) -> bool {
    receiver.kind == value.kind
        && receiver.range.is_none_or(|required| {
            value
                .guaranteed_range()
                .is_some_and(|range| required.contains(range))
        })
}
