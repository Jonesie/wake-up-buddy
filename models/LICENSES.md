# Model files

| File | Source | Licence |
|------|--------|---------|
| `face_detection_yunet_2023mar.onnx` | OpenCV Zoo, https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx | MIT |
| `face_landmark.onnx` | Google MediaPipe Face Mesh, https://storage.googleapis.com/mediapipe-assets/face_landmark.tflite, converted 2026-12-22 with `tf2onnx` (opset 13) | Apache-2.0 |
| `iris_landmark.onnx` | Google MediaPipe Iris, https://storage.googleapis.com/mediapipe-assets/iris_landmark.tflite, converted 2026-12-22 with `tf2onnx` (opset 13) | Apache-2.0 |

- `face_detection_yunet_2023mar.onnx`: input `input` [1,3,640,640] float BGR 0–255; outputs `cls_/obj_/bbox_/kps_` at strides 8/16/32.
- `face_landmark.onnx`: input `input_1` [1,192,192,3] float RGB; outputs `conv2d_21` [1,1,1,1404] (468 × xyz in 192-px input space) and `conv2d_31` [1,1,1,1] (face-presence logit).
- `iris_landmark.onnx`: input `input_1` [1,64,64,3] float RGB (one left eye; the right eye is mirrored first); outputs `output_eyes_contours_and_brows` [1,213] (71 × xyz; points 0–15 are the eyelid contour in Face Mesh order 33,7,163,144,145,153,154,155,133,246,161,160,159,158,157,173) and `output_iris` [1,15].

## Voice clips

`assets/mother-1.wav` and `assets/mother-2.wav` ("Wake up, lazy head!") were generated once with [Piper](https://github.com/rhasspy/piper) (MIT) using the `en_US-ljspeech-medium` voice, trained on the LJ Speech dataset (public domain).
