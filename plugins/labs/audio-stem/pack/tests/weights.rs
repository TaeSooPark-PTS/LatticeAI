//! Files as PyTorch writes them, in both of its forms.

use audio_stem_pack::torch::Saved;
use lattice_pack_sdk::PackResult;
use small_model::files::Source;

const FILES: [&[u8]; 2] = [
    include_bytes!("files/new.pth"),
    include_bytes!("files/old.pth"),
];

#[test]
fn both_forms_give_the_same_weights() -> PackResult<()> {
    for bytes in FILES {
        assert!(Saved::is(bytes));
        let file = Saved::read(bytes)?;
        let weight = file.get("weight", &[2, 3])?;
        assert_eq!(weight[0], -0.572_427_15);
        assert_eq!(weight[5], -0.507_934);
        assert_eq!(file.get("bias", &[2])?, [0.313_923_63, 0.281_399_8]);
        let view: Vec<f32> = (4..12).map(|value| value as f32).collect();
        assert_eq!(file.get("view", &[2, 4])?, view);
        assert_eq!(file.get("fine", &[2])?, [0.5, -2.0]);
        assert!(!file.has("count"));
        assert!(file.get("weight", &[3, 2]).is_err());
    }
    Ok(())
}

#[test]
fn a_file_cannot_ask_for_anything_else() {
    let refused = |bytes: &[u8]| Saved::read(bytes).err().map(|error| error.message);
    let code = refused(include_bytes!("files/code.pth")).unwrap_or_default();
    assert!(
        code.starts_with("the file holds more than weights"),
        "{code}"
    );
    let turned = refused(include_bytes!("files/turned.pth"));
    assert_eq!(turned.as_deref(), Some("the weights are not in one piece"));
}

#[test]
fn damaged_files_give_an_error() {
    for bytes in FILES {
        for cut in (0..bytes.len() - 30).step_by(7) {
            assert!(Saved::read(&bytes[..cut]).is_err());
        }
        for at in 0..bytes.len() {
            for change in [1, 0x80, 0xff] {
                let mut bytes = bytes.to_vec();
                bytes[at] ^= change;
                drop(Saved::read(&bytes));
            }
        }
    }
}
