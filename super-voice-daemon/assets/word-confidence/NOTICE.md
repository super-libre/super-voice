# Notice for reference.flac

`reference.flac` holds 67 short excerpts of the AMI Meeting Corpus. Nothing else is in it.

## AMI Meeting Corpus

- Creator: the AMI Consortium (the AMI project, EU FP6-506811). Licensing is administered on
  the consortium's behalf by the University of Edinburgh.
- Copyright (C) 2006, The AMI Consortium.
- Licence: Creative Commons Attribution 4.0 International (CC BY 4.0),
  https://creativecommons.org/licenses/by/4.0/ (full text:
  https://creativecommons.org/licenses/by/4.0/legalcode). The corpus's licence page,
  https://groups.inf.ed.ac.uk/ami/corpus/license.shtml, says: "The AMI corpus and its
  annotations are released under the Creative Commons Attribution 4.0 license agreement (also
  called CC BY 4.0)."
- Source: https://groups.inf.ed.ac.uk/ami/corpus/
- The excerpts come from the corpus as segmented by Kaldi's AMI s5 recipe and published by the
  University of Edinburgh's Centre for Speech Technology Research as the `edinburghcstr/ami`
  dataset, configuration `ihm` (individual headset microphones), split `train`, revision
  `46f28f2503e2ec48f8867a84eef356c70476beab`:
  https://huggingface.co/datasets/edinburghcstr/ami
- The corpus is described in: Carletta, J. et al. (2006). The AMI Meeting Corpus: A
  Pre-announcement. In Machine Learning for Multimodal Interaction (MLMI 2005), LNCS 3869,
  pp. 28-39. Springer.

### Changes made

1. 67 utterance segments were taken from the headset recordings of 58 meetings, as the dataset
   segments them. `reference.json` lists each one: its corpus id, meeting, headset, speaker
   id, its start and end time in the meeting, and where it sits in the file.
2. The segments were joined end to end, in order of id, into one file.
3. The samples were stored as 16-bit FLAC. Each sample is the same value as in the dataset (the
   dataset stores them as 32-bit floats that are exact 16-bit values). There is no gain change,
   no resampling, no filtering and no editing inside a segment.

### Disclaimer

As the licence says, the licensor offers the material as-is and makes no representations or
warranties of any kind concerning it (CC BY 4.0, section 5).

### No endorsement

Super Voice is not connected with, sponsored by or endorsed by the AMI Consortium or the
University of Edinburgh.

## Shipping it in a GPL-3.0 program

CC BY 4.0 allows copying and sharing the material, changed or not, for any purpose, provided
the attribution above goes with it (section 3(a)). The Free Software Foundation lists CC BY 4.0
as "compatible with all versions of the GNU GPL"
(https://www.gnu.org/licenses/license-list.html#ccby). This file stays under CC BY 4.0 when it
ships inside Super Voice: keep this notice next to it.
