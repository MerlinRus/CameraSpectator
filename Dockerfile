FROM python:3.13-slim-bookworm AS native
RUN pip download --only-binary=:all: --no-deps -d /wheels onnxruntime==1.32.0 imageio-ffmpeg==0.6.0
RUN python -m zipfile -e /wheels/onnxruntime-*.whl /tmp/ort \
 && python -m zipfile -e /wheels/imageio_ffmpeg-*.whl /tmp/video \
 && install -m 644 /tmp/ort/onnxruntime/capi/libonnxruntime.so.* /libonnxruntime.so \
 && install -m 755 /tmp/video/imageio_ffmpeg/binaries/ffmpeg-linux* /ffmpeg
COPY rust/prepare_rows.py yolox.onnx /model/
RUN pip install --no-cache-dir --only-binary=:all: numpy==2.2.6 onnx==1.23.2 \
 && python /model/prepare_rows.py /model/yolox.onnx /yolox-rows.onnx

FROM rust:1.88-slim-bookworm AS binary
WORKDIR /src
COPY rust/Cargo.toml rust/Cargo.lock rust/calibration.json ./
COPY rust/src ./src
RUN cargo build --locked --release -j1

FROM debian:bookworm-slim
WORKDIR /app
ENV ORT_DYLIB_PATH=/usr/local/lib/libonnxruntime.so
COPY --from=native /libonnxruntime.so /usr/local/lib/
COPY --from=native /ffmpeg /usr/local/bin/
COPY --from=binary /src/target/release/parking /usr/local/bin/
COPY --from=native /yolox-rows.onnx ./
COPY live.html landmarks-*.png edge-car-5.png ./
USER 65534:65534
ENTRYPOINT ["parking"]
