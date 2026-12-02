# Datasets

Datasets that research track R (`research/learned-poses/`) may draw on, and
the terms each is used under. Checked against the dataset's own licence
statement, not assumed.

**Hard rule: images, video and camera frames are never committed to this
repository, and HaGRID's images are never downloaded.** Only pre-extracted
landmark annotations (coordinates) are used from any dataset here.

## HaGRID (HAnd Gesture Recognition Image Dataset)

- URL: https://github.com/hukenovs/hagrid
- Licence: a variant of Creative Commons Attribution-ShareAlike 4.0
  International (CC BY-SA 4.0), per the licence notice in the HaGRID
  repository ("This work is licensed under a variant of Creative Commons
  Attribution-ShareAlike 4.0 International License. Please see the specific
  license.").
- What is used: landmark annotations only (hand keypoint coordinates shipped
  with the dataset). The HaGRID images themselves are not downloaded or
  committed.

## Google / Kaggle ASL Fingerspelling Recognition

- URL: https://www.kaggle.com/competitions/asl-fingerspelling/data
- Licence: CC BY 4.0 (Attribution 4.0 International), as tagged on the
  competition's data page.
- What is used: landmark annotations only — the MediaPipe-generated hand and
  face landmark coordinates included in the competition data. No video or
  camera frames from this dataset are downloaded or committed.
