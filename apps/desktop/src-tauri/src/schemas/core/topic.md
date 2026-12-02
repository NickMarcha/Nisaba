---
type: schema
name: topic
version: 1
properties:
  status:
    type: select
    options: [to stream, recorded, in progress, needs review, done]
  release_date:
    type: date
  recording_date:
    type: date
  channel:
    type: select
    options: [main, stream, board]
  owner:
    type: relation
    target_type: person
---
