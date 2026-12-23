precision highp int;
//EntryPoint composePS
#define composePS main
#define BLOOM 1
// Post process composition

#ifdef GL_ES
precision highp float;
#endif

uniform highp sampler2D _focusedTexture;
#if BLOOM
uniform highp sampler2D _unfocusedTexture;
#endif

varying vec2 v_TexCoord;

void main()
{
#if BLOOM
	highp vec4 focusedColor = texture2D(_focusedTexture, v_TexCoord);
	highp vec4 unfocusedColor = texture2D(_unfocusedTexture, v_TexCoord);
	gl_FragColor = focusedColor + unfocusedColor;
#else
	gl_FragColor = texture2D(_focusedTexture, v_TexCoord);
#endif
}