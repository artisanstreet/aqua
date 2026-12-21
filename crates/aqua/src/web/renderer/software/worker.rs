use js_sys::{Array, Promise, Uint8Array, Uint8ClampedArray};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, Url, Window, Worker};

const MAX_WAIT_MS: i32 = 15_000;

pub(super) struct RasterWorker {
    window: Window,
    worker: Worker,
}

impl RasterWorker {
    pub(super) async fn open(module: &Url) -> Result<Self, JsValue> {
        let window = web_sys::window().ok_or_else(|| JsValue::from_str("No browser window"))?;
        if module.origin() != window.location().origin()? {
            return Err(JsValue::from_str(
                "The raster module must share the page origin",
            ));
        }
        let script = wasm_bindgen::link_to!(
            inline_js = r#"
let renderer
async function render(data) {
    if (!renderer) {
        const [entry, module] = data
        const {initSync, AquaRaster} = await import(entry)
        initSync({module})
        renderer = new AquaRaster()
        self.postMessage(true)
        return
    }
    const image = renderer.draw(data)
    self.postMessage(image, [image.buffer])
}
self.onmessage = ({data}) => render(data).catch(error => self.postMessage(String(error)))
"#
        );
        let worker = Worker::new(&script);
        if script.starts_with("blob:") {
            Url::revoke_object_url(&script)?;
        }
        let this = Self {
            window,
            worker: worker?,
        };
        let init = Array::of2(&module.href().into(), &wasm_bindgen::module());
        let reply = this.exchange(&init, &Array::new()).await?;
        match reply.as_bool() {
            Some(true) => Ok(this),
            _ => Err(reply),
        }
    }

    pub(super) async fn draw(&self, packet: &[u8]) -> Result<Uint8ClampedArray, JsValue> {
        let bytes = Uint8Array::from(packet);
        self.exchange(&bytes, &Array::of1(&bytes.buffer()))
            .await?
            .dyn_into()
    }

    async fn exchange(&self, data: &JsValue, transfer: &Array) -> Result<JsValue, JsValue> {
        let mut alarm = None;
        let response = Promise::new(&mut |resolve, reject| {
            self.worker.set_onmessage(Some(&resolve));
            self.worker.set_onmessageerror(Some(&reject));
            self.worker.set_onerror(Some(&reject));
            alarm = Some(
                self.window
                    .set_timeout_with_callback_and_timeout_and_arguments_1(
                        &reject,
                        MAX_WAIT_MS,
                        &"The raster worker stopped responding".into(),
                    ),
            );
        });
        let handle = alarm
            .expect("invariant: the Promise executor installs the raster timeout synchronously")?;
        let reply = match self.worker.post_message_with_transfer(data, transfer) {
            Ok(()) => JsFuture::from(response).await,
            Err(error) => Err(error),
        };
        self.window.clear_timeout_with_handle(handle);
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.set_onmessageerror(None);
        Ok(reply?.dyn_into::<MessageEvent>()?.data())
    }
}

impl Drop for RasterWorker {
    fn drop(&mut self) {
        self.worker.terminate();
    }
}
