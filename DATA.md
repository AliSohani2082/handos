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
- Licence, as the specific licence itself puts it (`license/en_us.pdf` in that
  repository, read 4 December 2026): it opens "THIS LICENSE IS NOT A CREATIVE
  COMMONS LICENSE!" and then states that its text "is a rewording of a
  Creative Commons Corporation (Attribution-ShareAlike 4.0) license". So the
  terms are CC BY-SA 4.0's terms, reworded and issued by the dataset's authors
  rather than by Creative Commons: attribution and share-alike apply, but it
  is not a CC licence and carries none of CC's trademarks. Attribute to
  Kapitanov, Makhlyarchuk, Kvanchiani and Nagaev (HaGRID's authors and
  credits). One licence covers the whole dataset; the annotations are not
  licensed separately.
- What is used: landmark annotations only (hand keypoint coordinates shipped
  with the dataset), from the `annotations` link in HaGRID's own README,
  `.../hagrid_v2/annotations_with_landmarks/annotations.zip`. The HaGRID
  images themselves are not downloaded or committed.
- What this repository holds: no annotations. They are cached outside the
  working tree (`~/.cache/handos/hagrid`); what is committed is the embedder
  weights trained from them, not the annotations or a derivative of them.

## Google / Kaggle ASL Fingerspelling Recognition

- URL: https://www.kaggle.com/competitions/asl-fingerspelling/data
- Licence: CC BY 4.0 (Attribution 4.0 International), as tagged on the
  competition's data page.
- What is used: landmark annotations only — the MediaPipe-generated hand and
  face landmark coordinates included in the competition data. No video or
  camera frames from this dataset are downloaded or committed.
