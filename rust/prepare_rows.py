"""Make the existing YOLOX input height variable. All operators and weights stay identical."""
from pathlib import Path
import sys

import onnx


def prepare(source: Path, destination: Path) -> None:
    model = onnx.load(source)
    shape = model.graph.input[0].type.tensor_type.shape.dim
    if [d.dim_value for d in shape] != [1, 3, 640, 640]:
        raise ValueError("Expected the 640 x 640 OpenCV Zoo YOLOX model")
    shape[2].dim_param = "height"
    model.graph.output[0].type.tensor_type.shape.dim[1].dim_param = "anchors"
    del model.graph.value_info[:]
    onnx.checker.check_model(model)
    onnx.save(model, destination)


if __name__ == "__main__":
    prepare(Path(sys.argv[1]), Path(sys.argv[2]))
