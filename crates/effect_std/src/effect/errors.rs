use std::any::type_name;

use effect_rt::Defect;

use crate::cause::{Cause, Reason};

/// The cause with each typed failure turned into a defect carrying it, for a cause that typed
/// recovery does not handle but whose failure type changes.
pub(crate) fn reject_failures<E: Send + Sync + 'static, E2>(cause: Cause<E>) -> Cause<E2> {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            Reason::Fail(error) => Reason::Die(
                Defect::new(format!(
                    "an unrecovered failure of type `{}` accompanied a defect",
                    type_name::<E>()
                ))
                .and_payload(error),
            ),
            Reason::Die(defect) => Reason::Die(defect),
            Reason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id },
        })
        .collect();
    Cause::from_parts(reasons, annotations)
}
