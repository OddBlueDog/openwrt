//! What a modem's tools write (`uqmi`'s JSON, `umbim`'s lines), with a
//! network's own name in it, and the saved PIN's file.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_system::usb_internet::model::{Reading, Saved, valid_pin};
use milkflint_system::usb_internet::{umbim, uqmi};

fuzz_target!(|text: &str| {
    let mut reading = Reading::default();
    let _ = (uqmi::dms_sim(text), uqmi::uim_sim(text), uqmi::band(text));
    uqmi::serving(text, &mut reading);
    uqmi::signal(text, &mut reading);
    let _ = (umbim::sim(text), umbim::sim_missing(text));
    umbim::registration(text, &mut reading);
    assert!(
        reading
            .carrier
            .is_none_or(|c| !c.is_empty() && c.len() <= 256)
    );
    if let Some(saved) = Saved::parse(text) {
        assert!(valid_pin(saved.pin.expose()));
        assert_eq!(Saved::parse(&saved.text()), Some(saved));
    }
});
