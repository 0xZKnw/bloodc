// Compile a real C consumer against the generated header.
#include "exports.h"
#include <math.h>
#include <stdio.h>
#include <assert.h>

int main(void) {
    assert(hex_platform(3,1,0,0,0,0,0)==3);
    assert(hex_platform(0,0,1,0,0,0,0)==5);
    assert(hex_platform(0,0,0,1,1,0,0)==3);
    assert(hex_platform(0,0,0,0,0,0,1)==4);
    assert(hex_picker_show(3,4,0,0,0)==6);
    assert(hex_picker_show(1,2,0,0,0)==3);
    assert(hex_picker_press(1,0,0,0,1,0)==2);
    assert(hex_picker_press(3,0,0,0,1,0)==1);
    assert(hex_picker_lift(10,8.5)==1.5 && hex_picker_lift(10,9)==0);
    const uint8_t labels[]="blue\0green\0purple\0black";
    const uint8_t term[]="BL";
    assert(hex_picker_filter(labels,sizeof labels-1,term,2)==57);
    assert(hex_picker_filter(labels,sizeof labels-1,term,0)==63);
    assert(hex_picker_filter(NULL,1,term,2)==UINT32_MAX);
    assert(hex_band_key_wait()==401);
    assert(hex_band_drawing(0,3,0)==0 && hex_band_drawing(3,4,0)==1);
    assert(hex_band_tail(0,12)==12 && hex_band_tail(167,12)==0);
    assert(hex_band_letter(65536,1,1)==6);
    assert(hex_layout_attachment(100,315,0)==215 && hex_layout_attachment(100,314,0)==0);
    assert(hex_gesture_gaze(0,1,1)==2 && hex_gesture_gaze(1,1,1)==1);
    assert(hex_gesture_contact(35,10,60)==0.035);
    assert(hex_gesture_done(4,5)==0 && hex_gesture_done(5,5)==1);
    double state[2]={0,0};
    assert(hex_gesture_resume(state,2,300,250,600,100,200)==1);
    assert(state[0]==50 && state[1]==0.25);
    assert(hex_closing_still(0,0)==-1);
    assert(hex_ink_fade(180,100,1)==0.5 && hex_ink_fade(310,100,0)==0.5);
    const uint8_t levels[]={0,15,0};
    assert(hex_level(levels,3,12.5,75)==0.5 && hex_level(levels,3,25,75)==1);
    assert(hex_level(levels,3,75,75)==0 && isnan(hex_level(NULL,1,0,10)));
    assert(hex_tempo(-26)==-14625.0 && hex_tempo(0)==0);
    for(int i=-64;i<=1600;i++) {
        double beat=i/8.0;
        assert(fabs(hex_beat(hex_tempo(beat))-beat)<1e-9);
    }
    double pairs[]={100,0,200,0,300,0};
    hex_phrases(pairs,6,25);
    assert(pairs[0]==25 && pairs[1]==125 && pairs[2]==293 && pairs[3]==493 && pairs[4]==613 && pairs[5]==913);
    const double words[]={10,20,270};
    hex_nib(state,2,words,3,3,1000);
    assert(state[0]==270 && state[1]==655);
    assert(hex_sound_duration(0)==0.064 && hex_sound_trim(0)==0.62);
    assert(hex_sound_frames(0,48000)==3072 && hex_sound_frames(21,48000)==40032);
    assert(hex_sound_frames(21,8000)==0 && hex_sound_frames(0,1000)==0);
    assert(hex_sound_pan(50,100)==0 && hex_sound_pan(120,100)==0.38);
    assert(hex_sound_pan(-10,100)==-0.38 && hex_sound_pan(1,0)==0);
    assert(hex_caption(2,3,4,0)==2 && hex_caption(2,5,6,0)==3);
    assert(hex_look(0)==1 && hex_look(5)==6 && hex_look(26)==0);
    uint32_t page[28]={0};
    const uint32_t keys[]={1,2,1}, edits[]={0};
    assert(hex_revise(page,28,keys,3,edits,0)==0);
    assert(page[0]==3 && page[1]==2 && page[2]==1 && page[3]==2);
    puts("PASS C caller and 1665 timing round trips");
}
