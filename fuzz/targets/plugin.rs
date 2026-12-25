//! Plug-ins from anywhere: the package, its manifest, the module and what it does, and its
//! result.
#![no_main]

use std::sync::{Arc, LazyLock};
use viewer_plugin::{
    Control, Ended, ImageInfo, Images, Input, Job, Limits, Manifest, Module, Output, Package, run,
};

const EVERYTHING: &[u8] = br#"{"interface":1,"id":"a","name":"A","version":"1","author":"A",
    "kind":"other","works_on":"series","gives":["images","rois","table","message"],
    "memory_mb":16,"seconds":1}"#;
static MANIFEST: LazyLock<Arc<Manifest>> =
    LazyLock::new(|| Arc::new(Manifest::read(EVERYTHING).unwrap()));

struct Small;

impl Images for Small {
    fn read(&self, _: usize) -> Result<Arc<[f32]>, String> {
        Ok(Arc::new([1.0; 16]))
    }

    fn mask(&self, _: usize) -> Option<Vec<u8>> {
        Some(vec![1; 16])
    }

    fn write(&self, image: usize, values: Vec<f32>) -> Result<(), String> {
        assert!(image < 2 && values.len() == 16);
        assert!(values.iter().all(|v| v.is_finite()));
        Ok(())
    }
}

fn images() -> Vec<ImageInfo> {
    let image = ImageInfo {
        columns: 4,
        rows: 4,
        ..Default::default()
    };
    vec![image; 2]
}

fn output(out: &Output) {
    for roi in &out.rois {
        assert!(roi.image < 2);
        assert!(roi.roi.shape.handles().iter().all(|p| p.is_finite()));
        let _ = roi.roi.mask(4, 4);
    }
    if let Some(table) = &out.table {
        assert!(table.csv().lines().count() > table.rows.len());
    }
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    match kind % 4 {
        0 => {
            let Ok(manifest) = Manifest::read(data) else { return };
            let defaults = manifest.defaults();
            assert_eq!(manifest.settle(&defaults), defaults);
        }
        1 => {
            let _ = Package::read(data);
        }
        2 => {
            let Ok(module) = Module::new(data, &MANIFEST) else { return };
            let job = Job {
                manifest: Arc::clone(&MANIFEST),
                input: Input { images: images(), write: [0, 2], ..Default::default() },
                images: Arc::new(Small),
                limits: Limits { seconds: 1, threads: 1 },
            };
            match run(&module, job, &Arc::new(Control::default())) {
                Ok(out) => output(&out),
                // Would be a panic inside.
                Err(Ended::Broken(why)) => assert!(!why.contains("could not go on")),
                Err(_) => {}
            }
        }
        _ => {
            if let Ok(out) = Output::read(data, &MANIFEST, &images()) {
                output(&out);
            }
        }
    }
});
